//! M4 models one managed destination per run. Everything here, including
//! committed state and its independent confirmation, is a test fixture.

use super::{Approval, Attempt, Outcome, Session};
use crate::model::{Delivery, Object, Source};
use std::sync::Arc;

// Only the attempt travels to the simulated receiver. The policy and
// installation metadata stay in the recovery fixtures.
#[derive(Clone, Eq, PartialEq)]
struct AttemptRecord {
    sequence: u64,
    delivery: Arc<Object<Delivery>>,
    result: Option<Outcome>,
}

// Every durable change advances the commit number. Only consumption
// advances the destination sequence. Policy edits have their own generation.
#[derive(Clone, Eq, PartialEq)]
struct Snapshot {
    installation: u64,
    commit_id: u64,
    policy_generation: u64,
    policy: Arc<[u8]>,
    attempt: Option<AttemptRecord>,
}

#[derive(Clone, Eq, PartialEq)]
enum Store {
    Missing,
    Unreadable,
    Present(Snapshot),
}

impl Store {
    fn snapshot(&self) -> Option<&Snapshot> {
        match self {
            Self::Present(snapshot) => Some(snapshot),
            Self::Missing | Self::Unreadable => None,
        }
    }

    fn attempt(&self) -> Option<&AttemptRecord> {
        self.snapshot()?.attempt.as_ref()
    }

    fn next(&self) -> Option<Snapshot> {
        let mut next = self.snapshot()?.clone();
        next.commit_id = next.commit_id.checked_add(1)?;
        Some(next)
    }
}

// The driver can withhold this observation of a confirmed commit. It is
// outside the pair being restored. No real proof mechanism is modeled.
#[derive(Clone, Eq, PartialEq)]
struct Evidence(Snapshot);

// The driver keeps this separately from the writer's simulated storage.
// Compare immutable synthetic snapshots by value.
#[derive(Clone, Eq, PartialEq)]
enum Register {
    Confirmed(Snapshot),
    Registering(Snapshot),
    Pending(Snapshot),
}

impl Register {
    fn current(&self, saved: &Store) -> bool {
        matches!(self, Self::Confirmed(previous) if saved.snapshot() == Some(previous))
    }

    fn begin(&mut self, saved: &Store, next: &Snapshot) {
        assert!(self.current(saved));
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

    fn commit(&self, saved: &mut Store, next: &Snapshot) -> bool {
        let Some(previous) = saved.snapshot() else {
            return false;
        };
        if !matches!(self, Self::Pending(change) if change == next)
            || previous.installation != next.installation
            || previous.commit_id.checked_add(1) != Some(next.commit_id)
        {
            return false;
        }
        *saved = Store::Present(next.clone());
        true
    }

    // Only the driver can produce the independent confirmation event.
    fn confirm(&mut self, saved: &Store, receipt: &Snapshot) -> bool {
        if !matches!(self, Self::Pending(change) if change == receipt)
            || saved.snapshot() != Some(receipt)
        {
            return false;
        }
        *self = Self::Confirmed(receipt.clone());
        true
    }
}

struct Sample {
    source: Object<Source>,
    marker: u8,
}

struct Packet {
    record: AttemptRecord,
    sample: Sample,
}

struct Reply {
    record: AttemptRecord,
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
    Preparing(Snapshot),
    Consumed,
    Loaded(Sample),
    Sent,
    Replied(Outcome),
}

struct Writer<'a> {
    session: Session<'a>,
    store: Store,
    live: Option<Live>,
    stopped: bool,
}

impl<'a> Writer<'a> {
    fn restore(
        policy: &'a [u8],
        reviewer: &'a str,
        store: Store,
        register: &Register,
        evidence: Option<&Evidence>,
    ) -> Self {
        let verified = matches!(
            (store.snapshot(), evidence),
            (Some(image), Some(latest)) if image == &latest.0 && image.policy.as_ref() == policy
        );
        Self {
            stopped: !verified || !register.current(&store),
            store,
            session: Session::new(policy, reviewer),
            live: None,
        }
    }

    fn status(&self, register: &Register) -> Status {
        if self.stopped || !register.current(&self.store) {
            return Status::Stopped;
        }
        match self.store.attempt() {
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
        let Some(mut next) = self.store.next() else {
            return false;
        };
        let previous = next.attempt.as_ref().map_or(0, |r| r.sequence);
        let Some(sequence) = previous.checked_add(1) else {
            return false;
        };
        // Reuse M2's check of the exact approved caller and bounded input.
        let Some(attempt) = self.session.begin(grant, caller, request) else {
            return false;
        };
        let Ok(delivery) = serde_json::from_slice(request) else {
            return false;
        };
        next.attempt = Some(AttemptRecord {
            sequence,
            delivery: Arc::new(delivery),
            result: None,
        });
        register.begin(&self.store, &next);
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
        if !register.commit(&mut self.store, next) {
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
        let (Some(live), Some(record)) = (&mut self.live, self.store.attempt()) else {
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
            record: self.store.attempt()?.clone(),
            sample,
        })
    }

    fn accept(&mut self, reply: Reply) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        if !matches!(live.step, Step::Sent) || self.store.attempt() != Some(&reply.record) {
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
        let Some(mut resolved) = self.store.next() else {
            return false;
        };
        let Some(record) = &mut resolved.attempt else {
            return false;
        };
        if !self.session.report(attempt, Some(*result)) {
            return false;
        }
        record.result = Some(*result);
        if !self.commit_change(register, &resolved) {
            return false;
        }
        self.live = None;
        true
    }

    fn replace_policy(&mut self, register: &mut Register, policy: &'a [u8]) -> bool {
        if !self.available(register) {
            return false;
        }
        let Some(mut next) = self.store.next() else {
            return false;
        };
        let Some(generation) = next.policy_generation.checked_add(1) else {
            return false;
        };
        next.policy_generation = generation;
        next.policy = Arc::from(policy);
        if !self.commit_change(register, &next) {
            return false;
        }
        self.session.replace_policy(policy);
        true
    }

    fn commit_change(&mut self, register: &mut Register, next: &Snapshot) -> bool {
        register.begin(&self.store, next);
        register.mark() && register.commit(&mut self.store, next)
    }
}

mod tests;
