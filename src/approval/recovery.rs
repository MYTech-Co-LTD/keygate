//! M4 models one managed destination per run. Everything here, including
//! committed state and its independent confirmation, is a test fixture.

use super::{Approval, Attempt, Outcome, Session};
use crate::model::{Delivery, Object, Source};
use std::sync::Arc;

// One atomic replacement spends the approval, advances the destination
// sequence and reserves it for this attempt. Saving the result advances the
// commit number again, without changing the destination sequence.
#[derive(Clone, Eq, PartialEq)]
struct Record {
    commit_id: u64,
    sequence: u64,
    delivery: Arc<Object<Delivery>>,
    result: Option<Outcome>,
}

fn next_commit(saved: &Option<Record>) -> Option<u64> {
    saved.as_ref().map_or(0, |r| r.commit_id).checked_add(1)
}

// The driver keeps this separately from the writer's simulated storage.
// Compare immutable records by value. Confirmed(None) means a verified
// empty installation. Missing evidence must never create that state.
#[derive(Clone, Eq, PartialEq)]
enum Register {
    Confirmed(Option<Record>),
    Registering(Record),
    Pending(Record),
}

impl Register {
    fn current(&self, saved: &Option<Record>) -> bool {
        matches!(self, Self::Confirmed(previous) if previous == saved)
    }

    fn begin(&mut self, saved: &Option<Record>, next: &Record) {
        assert!(self.current(saved));
        assert_eq!(next_commit(saved), Some(next.commit_id));
        *self = Self::Registering(next.clone());
    }

    // The register must finish marking the change in progress before the
    // writer may replace its local record. Neither state permits delivery.
    fn mark(&mut self) -> bool {
        let Self::Registering(change) = self else {
            return false;
        };
        *self = Self::Pending(change.clone());
        true
    }

    fn commit(&self, saved: &mut Option<Record>, next: &Record) -> bool {
        if !matches!(self, Self::Pending(change) if change == next)
            || next_commit(saved) != Some(next.commit_id)
        {
            return false;
        }
        *saved = Some(next.clone());
        true
    }

    // Only the driver can produce the independent confirmation event.
    fn confirm(&mut self, saved: &Option<Record>, receipt: &Record) -> bool {
        if !matches!(self, Self::Pending(change) if change == receipt)
            || saved.as_ref() != Some(receipt)
        {
            return false;
        }
        *self = Self::Confirmed(Some(receipt.clone()));
        true
    }
}

struct Sample {
    source: Object<Source>,
    marker: u8,
}

struct Packet {
    record: Record,
    sample: Sample,
}

struct Reply {
    record: Record,
    outcome: Outcome,
}

#[derive(Debug, Eq, PartialEq)]
enum Status {
    Available,
    Active,
    Unknown,
    Known(Outcome),
    Stopped,
}

// A restart drops the M2 session and every live step, including any sample
// or unsaved reply. A saved reservation never recreates a dispatch capability.
struct Live {
    grant: Arc<Approval>,
    attempt: Arc<Attempt>,
    step: Step,
}

enum Step {
    Preparing(Record),
    Consumed,
    Loaded(Sample),
    Sent,
    Replied(Outcome),
}

struct Writer<'a> {
    session: Session<'a>,
    record: Option<Record>,
    live: Option<Live>,
    stopped: bool,
}

impl<'a> Writer<'a> {
    fn restore(
        policy: &'a [u8],
        reviewer: &'a str,
        saved: Option<Record>,
        register: &Register,
    ) -> Self {
        Self {
            stopped: !register.current(&saved),
            record: saved,
            session: Session::new(policy, reviewer),
            live: None,
        }
    }

    fn status(&self, register: &Register) -> Status {
        if self.stopped || !register.current(&self.record) {
            return Status::Stopped;
        }
        match &self.record {
            None => Status::Available,
            Some(record) => match record.result {
                Some(result) => Status::Known(result),
                None if self.live.is_some() => Status::Active,
                None => Status::Unknown,
            },
        }
    }

    fn available(&self, register: &Register) -> bool {
        matches!(self.status(register), Status::Available | Status::Known(_))
    }

    fn approve(
        &self,
        register: &Register,
        reviewer: &str,
        request: &[u8],
        displayed: &Object<Delivery>,
    ) -> Option<Arc<Approval>> {
        if !self.available(register) || request.len() > crate::MAX_REQUEST_BYTES {
            return None;
        }
        // Bind the proposal to the independent reviewer's exact display.
        // M2 still validates the complete policy and issues the grant.
        let proposal: Object<Delivery> = serde_json::from_slice(request).ok()?;
        if &proposal != displayed {
            return None;
        }
        self.session.approve(reviewer, request)
    }

    fn begin_consumption(
        &mut self,
        register: &mut Register,
        grant: &Arc<Approval>,
        caller: &str,
        request: &[u8],
    ) -> bool {
        if !self.available(register) {
            return false;
        }
        let previous = self.record.as_ref().map_or(0, |r| r.sequence);
        let Some(sequence) = previous.checked_add(1) else {
            return false;
        };
        let Some(commit_id) = next_commit(&self.record) else {
            return false;
        };
        // Reuse M2's check of the exact approved caller and bounded input.
        let Some(attempt) = self.session.begin(grant, caller, request) else {
            return false;
        };
        let Ok(delivery) = serde_json::from_slice(request) else {
            return false;
        };
        let next = Record {
            commit_id,
            sequence,
            delivery: Arc::new(delivery),
            result: None,
        };
        register.begin(&self.record, &next);
        self.live = Some(Live {
            grant: Arc::clone(grant),
            attempt,
            step: Step::Preparing(next),
        });
        true
    }

    fn commit_consumption(&mut self, register: &Register) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        let Step::Preparing(next) = &live.step else {
            return false;
        };
        if !register.commit(&mut self.record, next) {
            return false;
        }
        live.step = Step::Consumed;
        true
    }

    fn revoke(&mut self, reviewer: &str, grant: &Arc<Approval>) -> bool {
        let Some(live) = &self.live else {
            return self.session.revoke(reviewer, grant);
        };
        if reviewer != self.session.reviewer
            || !Arc::ptr_eq(grant, &live.grant)
            || !matches!(
                live.step,
                Step::Preparing(_) | Step::Consumed | Step::Loaded(_)
            )
        {
            return false;
        }
        // Cancellation can prevent a handoff, never undo consumption.
        self.live = None;
        true
    }

    fn read(
        &mut self,
        register: &Register,
        source: impl FnOnce(&Object<Source>) -> Sample,
    ) -> bool {
        if self.status(register) != Status::Active {
            return false;
        }
        let (Some(live), Some(record)) = (&mut self.live, &self.record) else {
            return false;
        };
        if !matches!(live.step, Step::Consumed) {
            return false;
        }
        let sample = source(&record.delivery.source);
        if sample.source != record.delivery.source {
            self.live = None;
            return false;
        }
        live.step = Step::Loaded(sample);
        true
    }

    fn handoff(&mut self, register: &Register) -> Option<Packet> {
        if self.status(register) != Status::Active {
            return None;
        }
        let live = self.live.as_mut()?;
        let sample = match std::mem::replace(&mut live.step, Step::Sent) {
            Step::Loaded(sample) => sample,
            previous => {
                live.step = previous;
                return None;
            }
        };
        Some(Packet {
            record: self.record.clone()?,
            sample,
        })
    }

    fn accept(&mut self, reply: Reply) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        if !matches!(live.step, Step::Sent) || self.record.as_ref() != Some(&reply.record) {
            return false;
        }
        live.step = Step::Replied(reply.outcome);
        true
    }

    fn save(&mut self, register: &mut Register) -> bool {
        if self.status(register) != Status::Active {
            return false;
        }
        let Some(Live {
            attempt,
            step: Step::Replied(result),
            ..
        }) = &self.live
        else {
            return false;
        };
        let Some(mut resolved) = self.record.clone() else {
            return false;
        };
        let Some(commit_id) = next_commit(&self.record) else {
            return false;
        };
        if !self.session.report(attempt, Some(*result)) {
            return false;
        }
        resolved.commit_id = commit_id;
        resolved.result = Some(*result);
        register.begin(&self.record, &resolved);
        if !register.mark() || !register.commit(&mut self.record, &resolved) {
            return false;
        }
        self.live = None;
        true
    }
}

mod tests;
