use super::*;
use crate::approval::Phase;
use serde_json::Value;

const POLICY: &[u8] = include_bytes!("../../../examples/policy.json");
const ENVIRONMENT: &[u8] = include_bytes!("../../../examples/environment.json");
const REPOSITORY: &[u8] = include_bytes!("../../../examples/repository.json");
const REVIEWER: &str = "operator";
const CALLER: &str = "build-helper";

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
    register: Register,
    events: Vec<Event>,
    stored: Option<Packet>,
    displayed: Option<Object<Delivery>>,
}

impl<'a> Driver<'a> {
    fn new(policy: &'a [u8], request: &'a [u8], scope: &'static str) -> Self {
        let register = Register::Confirmed(None);
        Self {
            policy,
            request,
            scope,
            writer: Writer::restore(policy, REVIEWER, None, &register),
            register,
            events: Vec::new(),
            stored: None,
            displayed: None,
        }
    }

    fn staging() -> Self {
        Self::new(POLICY, ENVIRONMENT, "environment")
    }

    fn restart(&mut self) {
        let saved = self.writer.record.take();
        self.writer = Writer::restore(self.policy, REVIEWER, saved, &self.register);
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

    fn acknowledge(&mut self, receipt: &Record) -> bool {
        if !self.register.confirm(&self.writer.record, receipt) {
            return false;
        }
        self.events.push(Confirmed);
        true
    }

    fn pending(&self) -> Record {
        let Register::Pending(change) = &self.register else {
            panic!("missing pending change")
        };
        change.clone()
    }

    fn confirm(&mut self) {
        assert!(self.acknowledge(&self.pending()));
    }

    fn check_confirmation(&self, result: Option<Outcome>) {
        let Register::Confirmed(Some(record)) = &self.register else {
            panic!("missing independent confirmation")
        };
        assert!(self.displayed.as_ref() == Some(record.delivery.as_ref()));
        assert_eq!(record.sequence, 1);
        assert_eq!(record.commit_id, if result.is_some() { 2 } else { 1 });
        assert_eq!(record.result, result);
        assert!(self.writer.record.as_ref() == Some(record));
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
        self.events.push(Handoff);
        Some(packet)
    }

    fn check_packet(&self, packet: &Packet) {
        let displayed = self.displayed.as_ref().unwrap();
        assert!(packet.record.delivery.as_ref() == displayed);
        assert!(packet.sample.source == displayed.source);
        assert_eq!(packet.sample.marker, 17);
    }

    // The receiver keeps the packet even when its reply is lost.
    fn receive(&mut self, packet: Packet, outcome: Outcome) -> Reply {
        self.check_packet(&packet);
        let record = packet.record.clone();
        if outcome == Outcome::Applied {
            assert!(self.stored.replace(packet).is_none());
            self.events.push(Write);
        }
        Reply { record, outcome }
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
        let saved = self.writer.record.clone();
        let register = self.register.clone();
        // Preview remains available. Both targets qualify for review in this
        // fixture, so rejection of the other scope cannot be a policy denial.
        for request in [ENVIRONMENT, REPOSITORY] {
            assert_eq!(
                crate::preview(self.policy, request),
                crate::Decision::Review
            );
        }
        let displayed = serde_json::from_value(review_delivery(self.policy, "repository")).unwrap();
        assert!(!self.writer.available(&self.register));
        assert!(
            self.writer
                .approve(&self.register, REVIEWER, REPOSITORY, &displayed)
                .is_none()
        );
        self.expect_blocked(old, Status::Stopped, before);
        assert!(self.writer.record == saved);
        assert!(self.register == register);
        assert_eq!(self.writer.status(&self.register), Status::Stopped);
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
    assert!(before.writer.record.is_none());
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
    pending.restart();
    pending.expect_blocked(&old, Status::Stopped, &[Consumed]);
    pending.confirm();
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
        let stale = run.writer.record.clone();
        let reply = run.send(outcome);
        assert!(run.writer.accept(reply));
        assert!(run.writer.save(&mut run.register));
        assert_eq!(run.writer.status(&run.register), Status::Stopped);
        assert!(run.review().is_none());
        run.confirm();
        let outdated = Writer::restore(run.policy, REVIEWER, stale, &run.register);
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
        assert_eq!(run.writer.record.as_ref().unwrap().sequence, 2);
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
    assert!(unfinished.writer.record.is_none());
    unfinished.expect_stopped(&grant, &[]);
    unfinished.restart();
    assert!(unfinished.register == Register::Registering(intent));
    assert!(unfinished.writer.record.is_none());
    unfinished.expect_stopped(&grant, &[]);

    // A stop at the atomic replacement can leave either complete image.
    // The new image also covers losing confirmation after local commit.
    for landed in [false, true] {
        let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
        let grant = run.review().unwrap();
        assert!(run.begin_consumption(&grant));
        assert!(run.register.mark());
        assert!(!run.register.mark());
        let pending = run.pending();
        assert!(run.displayed.as_ref() == Some(pending.delivery.as_ref()));
        assert_eq!(pending.result, None);
        assert_eq!((pending.commit_id, pending.sequence), (1, 1));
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
            assert!(run.writer.record.as_ref() == landed.then_some(&pending));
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
        let Register::Confirmed(Some(consumption)) = run.register.clone() else {
            panic!("missing consumption receipt")
        };
        let reply = run.send(outcome);
        assert!(run.writer.accept(reply));
        assert!(run.writer.save(&mut run.register));
        let result = run.pending();
        assert_eq!(result.result, Some(outcome));
        assert_eq!(result.sequence, consumption.sequence);
        assert_eq!(result.commit_id, consumption.commit_id + 1);
        assert!(result.delivery == consumption.delivery);
        assert!(run.writer.record.as_ref() == Some(&result));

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
        opposite.result = Some(match outcome {
            Outcome::Applied => Outcome::NotApplied,
            Outcome::NotApplied => Outcome::Applied,
        });
        for _ in 0..2 {
            for stale in [&consumption, &old_number, &no_result, &opposite] {
                assert!(!run.acknowledge(stale));
                assert!(run.pending() == result);
                assert!(run.writer.record.as_ref() == Some(&result));
                run.expect_stopped(&old, &expected);
            }
            run.restart();
            run.expect_stopped(&old, &expected);
        }
    }
}
