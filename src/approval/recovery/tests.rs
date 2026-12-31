use super::*;
use serde_json::Value;

const POLICY: &[u8] = include_bytes!("../../../examples/policy.json");
const ENVIRONMENT: &[u8] = include_bytes!("../../../examples/environment.json");
const REPOSITORY: &[u8] = include_bytes!("../../../examples/repository.json");
const REVIEWER: &str = "operator";
const CALLER: &str = "build-helper";
const INSTALLATION: u64 = 1;
const FORMAT: u64 = 1;

// A started instance has verified its registration, that no earlier
// instance can send and that its records are current. A test varies
// exactly one observation at a time.
const VERIFIED: Standing = Standing {
    registered: true,
    retired: true,
};

// A policy record seeded at installation or copied by a test.
fn policy_entry(policy: &[u8], generation: u64) -> PolicyRecord {
    let fixture: Value = serde_json::from_slice(policy).unwrap();
    PolicyRecord {
        tenant: Arc::from(fixture["context"]["tenant"].as_str().unwrap()),
        project: Arc::from(fixture["context"]["project"].as_str().unwrap()),
        generation,
        policy: Arc::from(policy),
    }
}

// Derive the grant from the trusted policy fixture, never from a proposal.
fn review_policy(scopes: &[&str]) -> Vec<u8> {
    let mut fixture: Value = serde_json::from_slice(POLICY).unwrap();
    let rules = fixture["rules"].as_array_mut().unwrap();
    rules.retain(|r| {
        scopes
            .iter()
            .any(|s| r["delivery"]["target"]["scope"] == *s)
    });
    assert_eq!(rules.len(), scopes.len());
    for rule in rules {
        rule["decision"] = "review".into();
    }
    serde_json::to_vec(&fixture).unwrap()
}

// The driver selects a trusted rule independently of the proposal and
// the writer's copy of the operation.
fn review_delivery(policy: &[u8], scope: &str) -> Value {
    let fixture: Value = serde_json::from_slice(policy).unwrap();
    let mut rules = fixture["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["decision"] == "review" && r["delivery"]["target"]["scope"] == scope);
    let rule = rules.next().unwrap();
    assert!(rules.next().is_none());
    rule["delivery"].clone()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Consumed,
    Confirmed,
    Read,
    Handoff,
    Write,
}

use Event::*;

// The driver owns the independent register, the synthetic source and receiver,
// and the only observation log. No interruption label is passed to the writer.
struct Driver<'a> {
    policy: &'a [u8],
    request: &'a [u8],
    scope: &'static str,
    writer: Writer<'a>,
    build: u64,
    standing: Standing,
    register: Register,
    evidence: Option<Evidence>,
    events: Vec<Event>,
    stored: Option<Packet>,
    in_flight: Vec<AttemptKey>,
    findings: Vec<Finding>,
    displayed: Option<Object<Delivery>>,
}

impl<'a> Driver<'a> {
    fn new(policy: &'a [u8], request: &'a [u8], scope: &'static str) -> Self {
        // This is the only installation step. Restart must never call it.
        let initial = Snapshot {
            installation: INSTALLATION,
            commit_id: 0,
            format: FORMAT,
            policies: vec![policy_entry(policy, 1)],
            attempts: Vec::new(),
        };
        let register = Register::Confirmed(initial.clone());
        let evidence = Some(Evidence(initial.clone()));
        Self {
            policy,
            request,
            scope,
            writer: Writer::restore(
                policy,
                REVIEWER,
                FORMAT,
                Store::Present(initial),
                &register,
                evidence.as_ref(),
                VERIFIED,
            ),
            build: FORMAT,
            standing: VERIFIED,
            register,
            evidence,
            events: Vec::new(),
            stored: None,
            in_flight: Vec::new(),
            findings: Vec::new(),
            displayed: None,
        }
    }

    fn staging() -> Self {
        Self::new(POLICY, ENVIRONMENT, "environment")
    }

    // Start another instance of the chosen build on the current records.
    // Only the driver's observations tell it what may be assumed.
    fn instance(&self) -> Writer<'a> {
        Writer::restore(
            self.policy,
            REVIEWER,
            self.build,
            self.writer.store.clone(),
            &self.register,
            self.evidence.as_ref(),
            self.standing,
        )
    }

    fn restart(&mut self) {
        self.writer = self.instance();
    }

    fn review(&mut self) -> Option<Arc<Approval>> {
        self.review_displaying(review_delivery(self.policy, self.scope))
    }

    fn review_displaying(&mut self, delivery: Value) -> Option<Arc<Approval>> {
        let displayed: Object<Delivery> = serde_json::from_value(delivery).unwrap();
        let grant = self
            .writer
            .approve(&self.register, REVIEWER, self.request, &displayed)?;
        let state = self.writer.session.state.lock().unwrap();
        let Phase::Approved(approved) = &state.phase else {
            panic!("missing approval")
        };
        assert!(Arc::ptr_eq(&grant, &approved.id));
        assert!(approved.delivery == displayed);
        self.displayed = Some(displayed);
        Some(grant)
    }

    fn begin_consumption(&mut self, grant: &Arc<Approval>) -> bool {
        self.writer
            .begin_consumption(&mut self.register, grant, CALLER, self.request)
    }

    fn commit_consumption(&mut self) -> bool {
        if !self.writer.commit_consumption(&self.register) {
            return false;
        }
        self.events.push(Consumed);
        true
    }

    fn consume(&mut self, grant: &Arc<Approval>) -> bool {
        self.begin_consumption(grant) && self.register.mark() && self.commit_consumption()
    }

    fn acknowledge(&mut self, receipt: &Snapshot) -> bool {
        if !self.register.confirm(&self.writer.store, receipt) {
            return false;
        }
        self.events.push(Confirmed);
        true
    }

    fn pending(&self) -> Snapshot {
        let Register::Pending(change) = &self.register else {
            panic!("missing pending change")
        };
        change.clone()
    }

    fn confirm(&mut self) {
        // Only the driver observing a live commit supplies fresh evidence.
        // A delayed receipt may complete the register without providing it.
        assert!(!self.writer.stopped);
        let observed = self.pending();
        assert!(self.acknowledge(&observed));
        self.evidence = Some(Evidence(observed));
    }

    fn check_confirmation(&self, result: Option<Outcome>) {
        let Register::Confirmed(snapshot) = &self.register else {
            panic!("missing independent confirmation")
        };
        let record = snapshot.attempts.last().unwrap();
        assert!(self.displayed.as_ref() == Some(record.key.delivery.as_ref()));
        assert_eq!(record.key.sequence, 1);
        assert_eq!(snapshot.commit_id, if result.is_some() { 2 } else { 1 });
        assert_eq!(record.result, result);
        assert!(self.writer.store.snapshot() == Some(snapshot));
    }

    fn read(&mut self) -> bool {
        self.writer.read(&self.register, |selected| {
            self.events.push(Read);
            let delivery = review_delivery(self.policy, self.scope);
            let source = serde_json::from_value(delivery["source"].clone()).unwrap();
            assert!(&source == selected);
            Sample { source, marker: 17 }
        })
    }

    fn handoff(&mut self) -> Option<Packet> {
        let packet = self.writer.handoff(&self.register)?;
        self.in_flight.push(packet.key.clone());
        self.events.push(Handoff);
        Some(packet)
    }

    fn check_packet(&self, packet: &Packet) {
        let displayed = self.displayed.as_ref().unwrap();
        assert!(packet.key.delivery.as_ref() == displayed);
        assert!(packet.sample.source == displayed.source);
        assert_eq!(packet.sample.marker, 17);
    }

    // The receiver's observation survives loss of the separate live reply.
    fn receive(&mut self, packet: Packet, outcome: Outcome) -> Reply {
        self.check_packet(&packet);
        let key = packet.key.clone();
        let index = self.in_flight.iter().position(|k| k == &key).unwrap();
        self.in_flight.remove(index);
        if outcome == Outcome::Applied {
            assert!(self.stored.replace(packet).is_none());
            self.events.push(Write);
        }
        self.findings.push(Finding {
            target: ReviewTarget {
                installation: INSTALLATION,
                key: key.clone(),
            },
            outcome,
        });
        Reply { key, outcome }
    }

    fn check_observations(&self, expected: &[Event]) {
        assert_eq!(self.events, expected);
        assert_eq!(self.stored.is_some(), expected.contains(&Write));
        if let Some(packet) = &self.stored {
            self.check_packet(packet);
        }
    }

    fn start(&mut self) -> Arc<Approval> {
        let grant = self.review().unwrap();
        assert!(self.consume(&grant));
        self.confirm();
        grant
    }

    fn send(&mut self, outcome: Outcome) -> Reply {
        assert!(self.read());
        assert!(!self.read());
        let packet = self.handoff().unwrap();
        self.receive(packet, outcome)
    }

    fn complete(&mut self, outcome: Outcome) -> Arc<Approval> {
        let old = self.start();
        let reply = self.send(outcome);
        assert!(self.writer.accept(reply));
        assert!(self.writer.save(&mut self.register));
        self.confirm();
        assert_eq!(self.writer.status(&self.register), Status::Known(outcome));
        old
    }

    fn expect_blocked(&mut self, old: &Arc<Approval>, status: Status, before: &[Event]) {
        assert_eq!(self.writer.status(&self.register), status);
        assert!(self.review().is_none());
        assert!(!self.consume(old));
        assert!(!self.read());
        assert!(self.handoff().is_none());
        assert!(!self.writer.save(&mut self.register));
        self.check_observations(before);
    }

    fn expect_reserved(&mut self, old: &Arc<Approval>, before: &[Event]) {
        for _ in 0..2 {
            self.restart();
            self.check_confirmation(None);
            self.expect_blocked(old, Status::Unknown, before);
        }
    }

    fn expect_stopped(&mut self, old: &Arc<Approval>, before: &[Event]) {
        let saved = self.writer.store.clone();
        let register = self.register.clone();
        // Preview remains available. Both targets qualify for review in this
        // fixture, so rejection of the other scope cannot be a policy denial.
        for request in [ENVIRONMENT, REPOSITORY] {
            assert_eq!(
                crate::preview(self.policy, request),
                crate::Decision::Review
            );
        }
        let displayed: Object<Delivery> =
            serde_json::from_value(review_delivery(self.policy, "repository")).unwrap();
        assert!(!self.writer.available(&self.register, &displayed));
        assert!(
            self.writer
                .approve(&self.register, REVIEWER, REPOSITORY, &displayed)
                .is_none()
        );
        self.expect_blocked(old, Status::Stopped, before);
        assert!(!self.writer.replace_policy(&mut self.register, self.policy));
        assert!(self.writer.store == saved);
        assert!(self.register == register);
        assert_eq!(self.writer.status(&self.register), Status::Stopped);
    }

    fn expect_recovery_stop(&mut self, old: &Arc<Approval>, before: &[Event]) {
        let image = self.writer.store.clone();
        let register = self.register.clone();
        let evidence = self.evidence.clone();
        for _ in 0..2 {
            self.restart();
            assert!(!self.commit_consumption());
            self.expect_stopped(old, before);
            // In particular, never replace a missing or unreadable image
            // with a new installation or repair a stale copy on startup.
            assert!(self.writer.store == image);
            assert!(self.register == register);
            assert!(self.evidence == evidence);
        }
    }
}

#[test]
fn t08_each_scope_requires_exact_review_and_one_confirmed_consumption() {
    // Even a matching display cannot turn a preview-only match into a grant.
    let repository = review_delivery(&review_policy(&["repository"]), "repository");
    assert!(
        Driver::new(POLICY, REPOSITORY, "repository")
            .review_displaying(repository)
            .is_none()
    );
    for (scope, request) in [("repository", REPOSITORY), ("environment", ENVIRONMENT)] {
        let policy = review_policy(&[scope]);
        let mut run = Driver::new(&policy, request, scope);
        let other = if scope == "repository" {
            "environment"
        } else {
            "repository"
        };
        assert!(
            run.review_displaying(review_delivery(&review_policy(&[other]), other))
                .is_none()
        );
        let mut stale = review_delivery(&policy, scope);
        stale["source"]["revision"] = 6.into();
        assert!(run.review_displaying(stale).is_none());
        assert!(run.displayed.is_none());
        let grant = run.review().unwrap();
        assert!(!run.read());
        assert!(run.consume(&grant));
        assert!(!run.consume(&grant));
        assert!(!run.read());
        assert!(run.handoff().is_none());
        run.confirm();
        run.check_confirmation(None);
        let reply = run.send(Outcome::Applied);
        assert!(!run.read());
        assert!(run.handoff().is_none());
        run.check_observations(&[Consumed, Confirmed, Read, Handoff, Write]);
        assert!(run.writer.accept(reply));
        assert!(run.writer.save(&mut run.register));
        run.confirm();
        run.check_confirmation(Some(Outcome::Applied));
        assert_eq!(
            run.writer.status(&run.register),
            Status::Known(Outcome::Applied)
        );
    }
}

#[test]
fn t14_revoke_on_either_side_of_consumption_prevents_the_read() {
    let mut before = Driver::staging();
    let grant = before.review().unwrap();
    assert!(before.writer.revoke(REVIEWER, &grant));
    assert!(!before.consume(&grant));
    assert!(before.writer.store.attempt().is_none());
    assert!(!before.read());
    assert!(before.handoff().is_none());
    before.check_observations(&[]);
    let fresh = before.review().unwrap();
    assert!(!before.consume(&grant));
    assert!(before.consume(&fresh));

    let mut after = Driver::staging();
    let grant = after.review().unwrap();
    assert!(after.consume(&grant));
    assert!(after.writer.revoke(REVIEWER, &grant));
    after.confirm();
    after.check_confirmation(None);
    after.expect_blocked(&grant, Status::Unknown, &[Consumed, Confirmed]);
}

#[test]
fn t22_restart_before_consumption_requires_fresh_approval() {
    let mut run = Driver::staging();
    let old = run.review().unwrap();
    run.restart();
    assert_eq!(run.writer.status(&run.register), Status::Available);
    assert!(!run.consume(&old));
    assert!(!run.read());
    assert!(run.handoff().is_none());
    run.check_observations(&[]);
    let fresh = run.review().unwrap();
    assert!(!run.consume(&old));
    assert!(run.consume(&fresh));
}

#[test]
fn t23_confirmed_consumption_blocks_a_new_review_after_restart() {
    let mut run = Driver::staging();
    let old = run.start();
    run.expect_reserved(&old, &[Consumed, Confirmed]);

    let mut loaded = Driver::staging();
    let old = loaded.start();
    assert!(loaded.read());
    loaded.expect_reserved(&old, &[Consumed, Confirmed, Read]);

    // Negative control. A pending confirmation cannot satisfy T23's
    // prerequisite. Even a late confirmation cannot restart this writer.
    let mut pending = Driver::staging();
    let old = pending.review().unwrap();
    assert!(pending.consume(&old));
    let delayed = pending.pending();
    pending.restart();
    pending.expect_blocked(&old, Status::Stopped, &[Consumed]);
    assert!(pending.acknowledge(&delayed));
    pending.expect_blocked(&old, Status::Stopped, &[Consumed, Confirmed]);
    pending.restart();
    pending.expect_blocked(&old, Status::Stopped, &[Consumed, Confirmed]);
}

#[test]
fn t24_receiver_write_survives_a_lost_reply_without_a_resend() {
    let mut run = Driver::staging();
    let old = run.start();
    let lost = run.send(Outcome::Applied);
    run.expect_reserved(&old, &[Consumed, Confirmed, Read, Handoff, Write]);
    assert!(!run.writer.accept(lost));
    assert_eq!(run.writer.status(&run.register), Status::Unknown);
}

#[test]
fn t25_a_reply_in_memory_cannot_resolve_a_restart() {
    for outcome in [Outcome::Applied, Outcome::NotApplied] {
        let mut run = Driver::staging();
        let old = run.start();
        let reply = run.send(outcome);
        assert!(run.writer.accept(reply));
        let mut expected = vec![Consumed, Confirmed, Read, Handoff];
        if outcome == Outcome::Applied {
            expected.push(Write);
        }
        run.expect_reserved(&old, &expected);
    }
}

#[test]
fn t26_only_confirmed_results_survive_and_neither_rearms_the_grant() {
    for outcome in [Outcome::Applied, Outcome::NotApplied] {
        let mut run = Driver::staging();
        let old = run.start();
        let stale = run.writer.store.clone();
        let reply = run.send(outcome);
        assert!(run.writer.accept(reply));
        assert!(run.writer.save(&mut run.register));
        assert_eq!(run.writer.status(&run.register), Status::Stopped);
        assert!(run.review().is_none());
        run.confirm();
        let outdated = Writer::restore(
            run.policy,
            REVIEWER,
            FORMAT,
            stale,
            &run.register,
            run.evidence.as_ref(),
            VERIFIED,
        );
        assert_eq!(outdated.status(&run.register), Status::Stopped);
        assert!(
            outdated
                .approve(
                    &run.register,
                    REVIEWER,
                    run.request,
                    run.displayed.as_ref().unwrap()
                )
                .is_none()
        );
        run.restart();
        run.check_confirmation(Some(outcome));
        assert_eq!(run.writer.status(&run.register), Status::Known(outcome));
        assert!(!run.consume(&old));
        assert!(!run.read());
        assert!(run.handoff().is_none());
        let mut expected = vec![Consumed, Confirmed, Read, Handoff];
        if outcome == Outcome::Applied {
            expected.push(Write);
        }
        expected.push(Confirmed);
        run.check_observations(&expected);
        let fresh = run.review().unwrap();
        assert!(!run.consume(&old));
        assert!(run.consume(&fresh));
        assert_eq!(run.writer.store.attempt().unwrap().key.sequence, 2);
    }
}

#[test]
fn t27_interruption_during_consumption_stops_all_writes() {
    let policy = review_policy(&["environment", "repository"]);
    assert!(
        Driver::new(&policy, REPOSITORY, "repository")
            .review()
            .is_some()
    );

    // Registration started but the change was never marked in progress.
    let mut unfinished = Driver::new(&policy, ENVIRONMENT, "environment");
    let grant = unfinished.review().unwrap();
    assert!(unfinished.begin_consumption(&grant));
    let Register::Registering(intent) = unfinished.register.clone() else {
        panic!("missing registration")
    };
    assert!(!unfinished.commit_consumption());
    assert!(!unfinished.acknowledge(&intent));
    assert!(unfinished.writer.store.attempt().is_none());
    unfinished.expect_stopped(&grant, &[]);
    unfinished.restart();
    assert!(unfinished.register == Register::Registering(intent));
    assert!(unfinished.writer.store.attempt().is_none());
    unfinished.expect_stopped(&grant, &[]);

    // A stop at the atomic replacement can leave either complete image.
    // The new image also covers losing confirmation after local commit.
    for landed in [false, true] {
        let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
        let initial = run.writer.store.clone();
        let grant = run.review().unwrap();
        assert!(run.begin_consumption(&grant));
        assert!(run.register.mark());
        assert!(!run.register.mark());
        let pending = run.pending();
        let attempt = pending.attempts.last().unwrap();
        assert!(run.displayed.as_ref() == Some(attempt.key.delivery.as_ref()));
        assert_eq!(attempt.result, None);
        assert_eq!((pending.commit_id, attempt.key.sequence), (1, 1));
        assert!(!run.acknowledge(&pending));
        let expected: &[Event] = if landed {
            assert!(run.commit_consumption());
            assert!(!run.commit_consumption());
            &[Consumed]
        } else {
            &[]
        };
        run.expect_stopped(&grant, expected);
        for _ in 0..2 {
            run.restart();
            assert!(run.pending() == pending);
            let expected_image = if landed {
                Some(&pending)
            } else {
                initial.snapshot()
            };
            assert!(run.writer.store.snapshot() == expected_image);
            assert!(!run.commit_consumption());
            run.expect_stopped(&grant, expected);
        }
    }
}

#[test]
fn t28_an_old_confirmation_cannot_publish_or_release_a_pending_result() {
    let policy = review_policy(&["environment", "repository"]);
    for outcome in [Outcome::Applied, Outcome::NotApplied] {
        let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
        let old = run.start();
        let Register::Confirmed(consumption) = run.register.clone() else {
            panic!("missing consumption receipt")
        };
        let reply = run.send(outcome);
        assert!(run.writer.accept(reply));
        assert!(run.writer.save(&mut run.register));
        let result = run.pending();
        let attempt = result.attempts.last().unwrap();
        let consumed = consumption.attempts.last().unwrap();
        assert_eq!(attempt.result, Some(outcome));
        assert_eq!(attempt.key.sequence, consumed.key.sequence);
        assert_eq!(result.commit_id, consumption.commit_id + 1);
        assert!(attempt.key.delivery == consumed.key.delivery);
        assert!(run.writer.store.snapshot() == Some(&result));

        let mut expected = vec![Consumed, Confirmed, Read, Handoff];
        if outcome == Outcome::Applied {
            expected.push(Write);
        }
        run.expect_stopped(&old, &expected);

        // Test the real old receipt and vary each part independently. A
        // stopped writer alone could mask a register that advanced in error.
        let mut old_number = result.clone();
        old_number.commit_id = consumption.commit_id;
        let mut no_result = consumption.clone();
        no_result.commit_id = result.commit_id;
        let mut opposite = result.clone();
        opposite.attempts.last_mut().unwrap().result = Some(match outcome {
            Outcome::Applied => Outcome::NotApplied,
            Outcome::NotApplied => Outcome::Applied,
        });
        for _ in 0..2 {
            for stale in [&consumption, &old_number, &no_result, &opposite] {
                assert!(!run.acknowledge(stale));
                assert!(run.pending() == result);
                assert!(run.writer.store.snapshot() == Some(&result));
                run.expect_stopped(&old, &expected);
            }
            run.restart();
            run.expect_stopped(&old, &expected);
        }
    }
}

#[test]
fn t29_missing_damaged_or_older_storage_stays_stopped() {
    let policy = review_policy(&["environment", "repository"]);
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let empty = run.writer.store.clone();
    let unused = run.review().unwrap();
    // Loss of an empty store cannot be treated as a verified first install.
    for image in [Store::Missing, Store::Unreadable] {
        run.writer.store = image;
        run.expect_recovery_stop(&unused, &[]);
    }
    run.writer.store = empty.clone();
    run.restart();
    assert_eq!(run.writer.status(&run.register), Status::Available);

    let old = run.start();
    let unresolved = run.writer.store.clone();
    let reply = run.send(Outcome::Applied);
    assert!(run.writer.accept(reply));
    assert!(run.writer.save(&mut run.register));
    run.confirm();
    let events = [Consumed, Confirmed, Read, Handoff, Write, Confirmed];
    run.check_observations(&events);
    let current = run.writer.store.snapshot().unwrap().clone();
    let attempt = current.attempts.last().unwrap();
    assert_eq!(
        attempt.key.sequence,
        unresolved.attempt().unwrap().key.sequence
    );
    assert_eq!(unresolved.attempt().unwrap().result, None);
    assert_eq!(attempt.result, Some(Outcome::Applied));

    // Also keep the current commit number while damaging just the result.
    let mut changed = current.clone();
    changed.attempts.last_mut().unwrap().result = Some(Outcome::NotApplied);
    let mut foreign = current.clone();
    foreign.installation += 1;
    for image in [
        Store::Missing,
        Store::Unreadable,
        empty,
        unresolved,
        Store::Present(changed),
        Store::Present(foreign),
    ] {
        run.writer.store = image;
        run.expect_recovery_stop(&old, &events);
    }

    // The previous complete store would reopen a destination now reserved
    // by a later attempt. Restore it without changing the current register.
    run.writer.store = Store::Present(current.clone());
    run.restart();
    assert_eq!(
        run.writer.status(&run.register),
        Status::Known(Outcome::Applied)
    );
    let later = run.start();
    assert_eq!(run.writer.store.attempt().unwrap().key.sequence, 2);
    run.writer.store = Store::Present(current);
    let mut reserved = events.to_vec();
    reserved.extend([Consumed, Confirmed]);
    run.expect_recovery_stop(&later, &reserved);

    check_policy_rollback_without_an_attempt(&policy);
}

fn check_policy_rollback_without_an_attempt(policy: &[u8]) {
    let mut fixture: Value = serde_json::from_slice(policy).unwrap();
    let mut rule = fixture["rules"][0].clone();
    rule["delivery"]["source"]["revision"] = 8.into();
    rule["decision"] = "match".into();
    let added = serde_json::to_vec(&rule["delivery"]).unwrap();
    fixture["rules"].as_array_mut().unwrap().push(rule);
    let replacement = serde_json::to_vec(&fixture).unwrap();
    assert_eq!(crate::preview(policy, &added), crate::Decision::Deny);
    assert_eq!(crate::preview(&replacement, &added), crate::Decision::Match);
    for request in [REPOSITORY, ENVIRONMENT] {
        assert_eq!(crate::preview(policy, request), crate::Decision::Review);
        assert_eq!(
            crate::preview(&replacement, request),
            crate::Decision::Review
        );
    }
    let mut run = Driver::new(policy, ENVIRONMENT, "environment");
    let previous = run.writer.store.snapshot().unwrap().clone();
    let old = run.review().unwrap();
    assert!(run.writer.replace_policy(&mut run.register, &replacement));
    run.policy = &replacement;
    assert_eq!(run.writer.status(&run.register), Status::Stopped);
    run.confirm();
    run.restart();
    assert_eq!(run.writer.status(&run.register), Status::Available);
    assert!(!run.consume(&old));
    let current = run.writer.store.snapshot().unwrap().clone();
    assert!(previous.attempts.is_empty() && current.attempts.is_empty());
    assert_eq!(current.commit_id, previous.commit_id + 1);
    let before = previous.policy("orchard", "orders").unwrap();
    let after = current.policy("orchard", "orders").unwrap();
    assert_eq!(after.generation, before.generation + 1);
    assert!(after.policy.as_ref() == replacement);

    // Retain the new commit and vary one field at a time. Give the writer
    // the policy from the restored image so that it cannot rely on a hint.
    let old_entry = before.clone();
    let mut old_bytes = current.clone();
    old_bytes.policy_mut("orchard", "orders").unwrap().policy = old_entry.policy.clone();
    let mut old_generation = current;
    old_generation
        .policy_mut("orchard", "orders")
        .unwrap()
        .generation = old_entry.generation;
    for (image, bytes) in [
        (previous, policy),
        (old_bytes, policy),
        (old_generation, replacement.as_slice()),
    ] {
        run.writer.store = Store::Present(image);
        run.policy = bytes;
        run.expect_recovery_stop(&old, &[Confirmed]);
    }
}

#[test]
fn t30_matching_copies_without_independent_evidence_stop_both_histories() {
    let policy = review_policy(&["environment", "repository"]);
    let mut normal = Driver::new(&policy, ENVIRONMENT, "environment");
    let mut rolled = Driver::new(&policy, ENVIRONMENT, "environment");
    let original = normal.complete(Outcome::NotApplied);
    rolled.complete(Outcome::NotApplied);
    let saved = rolled.writer.store.clone();
    let registered = rolled.register.clone();
    assert!(normal.writer.store == saved && normal.register == registered);
    normal.restart();
    assert_eq!(
        normal.writer.status(&normal.register),
        Status::Known(Outcome::NotApplied)
    );
    assert!(normal.review().is_some());
    let extra = rolled.complete(Outcome::Applied);
    assert!(rolled.writer.store.snapshot() == rolled.evidence.as_ref().map(|e| &e.0));
    let first = [Consumed, Confirmed, Read, Handoff, Confirmed];
    let mut both = first.to_vec();
    both.extend([Consumed, Confirmed, Read, Handoff, Write, Confirmed]);
    normal.check_observations(&first);
    rolled.check_observations(&both);
    rolled.writer.store = saved;
    rolled.register = registered;
    assert!(normal.policy == rolled.policy);
    assert!(normal.writer.store == rolled.writer.store);
    assert!(normal.register == rolled.register);
    let earlier = &normal.evidence.as_ref().unwrap().0;
    let later = &rolled.evidence.as_ref().unwrap().0;
    assert!(normal.writer.store.snapshot() == Some(earlier));
    assert_eq!(earlier.installation, later.installation);
    assert_eq!((earlier.commit_id, later.commit_id), (2, 4));
    // Positive evidence of a newer commit also rules out the older pair.
    rolled.expect_recovery_stop(&extra, &both);

    // A matching commit number alone cannot bind evidence to an installation
    // or distinguish two conflicting results for the same attempt.
    let mut other_installation = normal.writer.store.snapshot().unwrap().clone();
    other_installation.installation += 1;
    let mut other_result = normal.writer.store.snapshot().unwrap().clone();
    other_result.attempts.last_mut().unwrap().result = Some(Outcome::Applied);
    for mismatch in [other_installation, other_result] {
        normal.evidence = Some(Evidence(mismatch));
        normal.expect_recovery_stop(&original, &first);
    }

    // Both writers now have identical recovery inputs and no evidence from
    // outside the pair. Only the driver knows about the additional write.
    normal.evidence = None;
    rolled.evidence = None;
    normal.expect_recovery_stop(&original, &first);
    rolled.expect_recovery_stop(&extra, &both);
}

mod handoff;
mod lifecycle;
mod reconciliation;
mod steps;
mod tenants;
