//! M4 models one active operation. Unknown reservations at other destinations
//! survive in the same synthetic, independently confirmed snapshot. An
//! instance runs only after the driver verifies the registration, the end of
//! earlier instances and the current record. A stopped instance never resumes.
//! The record keeps one policy for each tenant and project, while a location
//! is occupied once across them.

use super::{Approval, Attempt, Outcome, Phase, Session};
use crate::model::{Delivery, Object, Policy, Source, identifier};
use std::sync::Arc;

// Only the attempt travels to the simulated receiver. The policy and
// installation metadata stay in the recovery fixtures.
#[derive(Clone, Eq, PartialEq)]
struct AttemptKey {
    operation_id: u64,
    attempt_id: u64,
    sequence: u64,
    delivery: Arc<Object<Delivery>>,
}

#[derive(Clone, Eq, PartialEq)]
struct AttemptRecord {
    key: AttemptKey,
    caller: Arc<str>,
    approver: Arc<str>,
    result: Option<Outcome>,
}

// Each tenant and project keeps its own policy and generation. One record
// holds every policy and attempt so that a location is occupied once across
// tenants.
#[derive(Clone, Eq, PartialEq)]
struct PolicyRecord {
    tenant: Arc<str>,
    project: Arc<str>,
    generation: u64,
    policy: Arc<[u8]>,
}

// Every durable change advances the commit number. Only consumption
// advances the destination sequence. Policy edits have their own generation.
// An upgrade advances the record format once and keeps everything else.
#[derive(Clone, Eq, PartialEq)]
struct Snapshot {
    installation: u64,
    commit_id: u64,
    format: u64,
    policies: Vec<PolicyRecord>,
    attempts: Vec<AttemptRecord>,
}

// Records belong to the tenant and project of their source.
fn own(record: &AttemptRecord, tenant: &str, project: &str) -> bool {
    let source = &record.key.delivery.source;
    source.tenant.as_str() == tenant && source.project.as_str() == project
}

impl Snapshot {
    // Occupancy is by location, regardless of the tenant that holds it.
    fn at(&self, delivery: &Delivery) -> Option<&AttemptRecord> {
        self.latest_matching(|record| record.key.delivery.overlaps_location(delivery))
    }

    // What one tenant and project may see at a location.
    fn view(&self, delivery: &Delivery, tenant: &str, project: &str) -> Option<&AttemptRecord> {
        self.latest_matching(|record| {
            own(record, tenant, project) && record.key.delivery.overlaps_location(delivery)
        })
    }

    // A known result for an overlapping path must never hide an unresolved
    // reservation for the same repository number.
    fn latest_matching(&self, matched: impl Fn(&AttemptRecord) -> bool) -> Option<&AttemptRecord> {
        let mut matching = self.attempts.iter().rev().filter(|record| matched(record));
        let latest = matching.next()?;
        if latest.result.is_none() {
            return Some(latest);
        }
        matching
            .find(|record| record.result.is_none())
            .or(Some(latest))
    }

    fn latest_own(&self, tenant: &str, project: &str) -> Option<&AttemptRecord> {
        self.attempts
            .iter()
            .rev()
            .find(|record| own(record, tenant, project))
    }

    fn latest_own_mut(&mut self, tenant: &str, project: &str) -> Option<&mut AttemptRecord> {
        self.attempts
            .iter_mut()
            .rev()
            .find(|record| own(record, tenant, project))
    }

    // An unresolved reservation another tenant or project holds at a location.
    fn held_by_other(&self, delivery: &Delivery, tenant: &str, project: &str) -> bool {
        self.attempts.iter().any(|record| {
            record.result.is_none()
                && record.key.delivery.overlaps_location(delivery)
                && !own(record, tenant, project)
        })
    }

    fn policy(&self, tenant: &str, project: &str) -> Option<&PolicyRecord> {
        self.policies
            .iter()
            .find(|entry| entry.tenant.as_ref() == tenant && entry.project.as_ref() == project)
    }

    fn policy_mut(&mut self, tenant: &str, project: &str) -> Option<&mut PolicyRecord> {
        self.policies
            .iter_mut()
            .find(|entry| entry.tenant.as_ref() == tenant && entry.project.as_ref() == project)
    }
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
        self.snapshot()?.attempts.last()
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
    key: AttemptKey,
    sample: Sample,
}

#[derive(Clone)]
struct Reply {
    key: AttemptKey,
    outcome: Outcome,
}

// Current authority comes from the trusted fixture, separately from the
// proposal, original approval and receiver reply. A restart clears it.
#[derive(Clone, Copy)]
struct ReviewAuthority<'a> {
    reviewer: &'a str,
    tenant: &'a str,
    project: &'a str,
}

#[derive(Clone, Eq, PartialEq)]
struct ReviewTarget {
    installation: u64,
    key: AttemptKey,
}

#[derive(Clone)]
struct Finding {
    target: ReviewTarget,
    outcome: Outcome,
}

// Only the independent finding can carry a definitive outcome. Weak
// evidence is represented by its kind, without retaining any input text.
enum ReviewMaterial<'a> {
    Name,
    Timestamp,
    NewApproval,
    Independent(&'a Finding),
}

struct WritesEnded(ReviewTarget);

// What the driver has independently established about the installation
// when an instance starts. An upgrade or an uninstall can leave either
// part unverified. No real registration or account check is modeled.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Standing {
    // The service registration of this build is in force.
    registered: bool,
    // No earlier instance of the installation can still send.
    retired: bool,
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

// The tenant and project named by a policy. A policy that does not parse
// leaves the writer without one, so it never runs.
fn policy_scope(policy: &[u8]) -> (Arc<str>, Arc<str>) {
    match serde_json::from_slice::<Object<Policy>>(policy) {
        Ok(parsed) => (
            Arc::from(parsed.context.tenant.as_str()),
            Arc::from(parsed.context.project.as_str()),
        ),
        Err(_) => (Arc::from(""), Arc::from("")),
    }
}

struct Writer<'a> {
    session: Session<'a>,
    build: u64,
    store: Store,
    live: Option<Live>,
    migration: Option<Snapshot>,
    authority: Option<ReviewAuthority<'a>>,
    tenant: Arc<str>,
    project: Arc<str>,
    stopped: bool,
}

impl<'a> Writer<'a> {
    fn restore(
        policy: &'a [u8],
        reviewer: &'a str,
        build: u64,
        store: Store,
        register: &Register,
        evidence: Option<&Evidence>,
        standing: Standing,
    ) -> Self {
        let (tenant, project) = policy_scope(policy);
        let verified = matches!(
            (store.snapshot(), evidence),
            (Some(image), Some(latest))
                if image == &latest.0
                    && image
                        .policy(&tenant, &project)
                        .is_some_and(|entry| entry.policy.as_ref() == policy)
        );
        // A record that is complete and current is not enough. The driver
        // must also have established the registration of this build and that
        // no earlier instance can still send. Neither can be read from the
        // restored pair. An instance that starts without either never runs.
        let admitted = register.current(&store) && standing.registered && standing.retired;
        Self {
            stopped: !verified || !admitted,
            store,
            build,
            session: Session::new(policy, reviewer),
            live: None,
            migration: None,
            authority: None,
            tenant,
            project,
        }
    }

    // The latest attempt of this writer's own tenant and project.
    fn current_attempt(&self) -> Option<&AttemptRecord> {
        self.store
            .snapshot()
            .and_then(|snapshot| snapshot.latest_own(&self.tenant, &self.project))
    }

    // An upgrade or an uninstall first stops this instance. When it is
    // unclear whether that happened, the driver stops it as well. Either
    // way the instance drops any live step, loaded sample, unsaved reply and
    // marked change. Its unused grant can no longer be used, and it never
    // resumes. A later instance must verify the records and that this one
    // can no longer send.
    fn freeze(&mut self) {
        self.stopped = true;
        self.live = None;
        self.migration = None;
    }

    // Only the upgraded build itself migrates, one format at a time. The
    // complete record changes through the usual registered change, so an
    // interrupted migration leaves the same unfinished states as any other.
    fn begin_migration(&mut self, register: &mut Register) -> bool {
        if self.stopped
            || self.live.is_some()
            || self.migration.is_some()
            || !register.current(&self.store)
        {
            return false;
        }
        let Some(mut next) = self.store.next() else {
            return false;
        };
        if next.format.checked_add(1) != Some(self.build) {
            return false;
        }
        next.format = self.build;
        register.begin(&self.store, &next);
        self.migration = Some(next);
        true
    }

    // The instance that began the migration may land it. A later instance
    // finds an unfinished entry and stays stopped, as in T27 and T28.
    fn commit_migration(&mut self, register: &Register) -> bool {
        let Some(next) = self.migration.clone() else {
            return false;
        };
        if !register.commit(&mut self.store, &next) {
            return false;
        }
        self.migration = None;
        true
    }

    // A build never operates a record in another format.
    fn halted(&self, register: &Register) -> bool {
        self.stopped
            || !register.current(&self.store)
            || !self
                .store
                .snapshot()
                .is_some_and(|image| image.format == self.build)
    }

    fn status(&self, register: &Register) -> Status {
        self.status_of(register, self.current_attempt())
    }

    // A view shows only the attempts of this writer's tenant and project.
    fn status_at(&self, register: &Register, delivery: &Delivery) -> Status {
        let record = self
            .store
            .snapshot()
            .and_then(|snapshot| snapshot.view(delivery, &self.tenant, &self.project));
        self.status_of(register, record)
    }

    fn status_of(&self, register: &Register, record: Option<&AttemptRecord>) -> Status {
        if self.halted(register) {
            return Status::Stopped;
        }
        match record {
            None => Status::Available,
            Some(record) => match record.result {
                Some(result) => Status::Known(result),
                None if self.live.is_some()
                    && self
                        .current_attempt()
                        .is_some_and(|own| own.key == record.key) =>
                {
                    Status::Active
                }
                None => Status::Unknown,
            },
        }
    }

    // Another tenant's or project's unresolved reservation at the same
    // location blocks this proposal with the same refusal as any other
    // ineligible request. This writer's view stays empty.
    fn available(&self, register: &Register, delivery: &Delivery) -> bool {
        self.live.is_none()
            && matches!(
                self.status_at(register, delivery),
                Status::Available | Status::Known(_)
            )
            && !self.store.snapshot().is_some_and(|snapshot| {
                snapshot.held_by_other(delivery, &self.tenant, &self.project)
            })
    }

    fn approve(
        &self,
        register: &Register,
        reviewer: &str,
        request: &[u8],
        displayed: &Object<Delivery>,
    ) -> Option<Arc<Approval>> {
        if !self.available(register, displayed) || request.len() > crate::MAX_REQUEST_BYTES {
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
        if request.len() > crate::MAX_REQUEST_BYTES {
            return false;
        }
        let Ok(delivery) = serde_json::from_slice::<Object<Delivery>>(request) else {
            return false;
        };
        if !self.available(register, &delivery) {
            return false;
        }
        let Some(mut next) = self.store.next() else {
            return false;
        };
        let previous = next.at(&delivery).map_or(0, |record| record.key.sequence);
        let Some(sequence) = previous.checked_add(1) else {
            return false;
        };
        let Some(attempt_id) = next
            .attempts
            .last()
            .map_or(0, |r| r.key.attempt_id)
            .checked_add(1)
        else {
            return false;
        };
        // Reuse M2's check of the exact approved caller and bounded input.
        let Some(attempt) = self.session.begin(grant, caller, request) else {
            return false;
        };
        // The consumption commit identifies the operation in this fixture.
        // The attempt counter advances once per consumption across locations.
        next.attempts.push(AttemptRecord {
            key: AttemptKey {
                operation_id: next.commit_id,
                attempt_id,
                sequence,
                delivery: Arc::new(delivery),
            },
            caller: Arc::from(caller),
            approver: Arc::from(self.session.reviewer),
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
        let Some(key) = self.current_attempt().map(|record| record.key.clone()) else {
            return false;
        };
        let Some(live) = &mut self.live else {
            return false;
        };
        if !matches!(live.step, Step::Consumed) {
            return false;
        }
        let sample = source(&key.delivery.source);
        if sample.source != key.delivery.source {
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
        let key = self.current_attempt()?.key.clone();
        let live = self.live.as_mut()?;
        let sample = match std::mem::replace(&mut live.step, Step::Sent) {
            Step::Loaded(sample) => sample,
            previous => {
                live.step = previous;
                return None;
            }
        };
        Some(Packet { key, sample })
    }

    fn accept(&mut self, reply: Reply) -> bool {
        let current = self.current_attempt().map(|record| record.key.clone());
        let Some(live) = &mut self.live else {
            return false;
        };
        if !matches!(live.step, Step::Sent) || current.as_ref() != Some(&reply.key) {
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
        let Some(record) = resolved.latest_own_mut(&self.tenant, &self.project) else {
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

    fn reconcile(
        &mut self,
        register: &mut Register,
        reviewer: &str,
        selected: &ReviewTarget,
        material: ReviewMaterial<'_>,
        ended: Option<&WritesEnded>,
    ) -> bool {
        let (Some(authority), ReviewMaterial::Independent(finding), Some(ended)) =
            (self.authority, material, ended)
        else {
            return false;
        };
        let delivery = &selected.key.delivery;
        if self.live.is_some()
            || self.status_at(register, delivery) != Status::Unknown
            || !self
                .session
                .state
                .lock()
                .is_ok_and(|state| matches!(state.phase, Phase::Idle | Phase::Resolved(..)))
            || !identifier(reviewer)
            || authority.reviewer != reviewer
            || authority.tenant != self.tenant.as_ref()
            || authority.project != self.project.as_ref()
            || &finding.target != selected
            || &ended.0 != selected
        {
            return false;
        }
        let Some(mut next) = self.store.next() else {
            return false;
        };
        // Resolve exactly one outstanding reservation. The latest attempt
        // overall may be a completed write for a different destination.
        let mut unresolved = next.attempts.iter_mut().filter(|r| {
            r.result.is_none()
                && r.key.delivery.overlaps_location(delivery)
                && own(r, &self.tenant, &self.project)
        });
        let Some(record) = unresolved.next() else {
            return false;
        };
        if unresolved.next().is_some()
            || next.installation != selected.installation
            || record.key != selected.key
            || record.caller.as_ref() == reviewer
            || record.approver.as_ref() == reviewer
        {
            return false;
        }
        record.result = Some(finding.outcome);
        self.commit_change(register, &next)
    }

    fn replace_policy(&mut self, register: &mut Register, policy: &'a [u8]) -> bool {
        if self.status(register) == Status::Stopped || self.live.is_some() {
            return false;
        }
        // A policy names the tenant and project it governs. Only that scope
        // may replace its own entry, and only while it has no unresolved
        // attempt. Another tenant's attempts and policies do not block it.
        let (tenant, project) = policy_scope(policy);
        if tenant.as_ref() != self.tenant.as_ref() || project.as_ref() != self.project.as_ref() {
            return false;
        }
        let Some(mut next) = self.store.next() else {
            return false;
        };
        if next
            .attempts
            .iter()
            .any(|r| r.result.is_none() && own(r, &self.tenant, &self.project))
        {
            return false;
        }
        let Some(entry) = next.policy_mut(&self.tenant, &self.project) else {
            return false;
        };
        let Some(generation) = entry.generation.checked_add(1) else {
            return false;
        };
        entry.generation = generation;
        entry.policy = Arc::from(policy);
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
