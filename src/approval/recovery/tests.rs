use super::*;
use crate::approval::Phase;
use serde_json::Value;

const POLICY: &[u8] = include_bytes!("../../../examples/policy.json");
const ENVIRONMENT: &[u8] = include_bytes!("../../../examples/environment.json");
const REPOSITORY: &[u8] = include_bytes!("../../../examples/repository.json");
const REVIEWER: &str = "operator";
const CALLER: &str = "build-helper";

// Derive the grant from the trusted policy fixture, never from a proposal.
fn review_policy(scope: &str) -> Vec<u8> {
    let mut fixture: Value = serde_json::from_slice(POLICY).unwrap();
    let rules = fixture["rules"].as_array_mut().unwrap();
    rules.retain(|r| r["delivery"]["target"]["scope"] == scope);
    assert_eq!(rules.len(), 1);
    rules[0]["decision"] = "review".into();
    serde_json::to_vec(&fixture).unwrap()
}

// Each run has one trusted review rule. Its display is resolved without
// consulting the proposal or the writer's copy of the operation.
fn review_delivery(policy: &[u8]) -> Value {
    let fixture: Value = serde_json::from_slice(policy).unwrap();
    let mut rules = fixture["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["decision"] == "review");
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
    writer: Writer<'a>,
    register: Register,
    events: Vec<Event>,
    stored: Option<Packet>,
    displayed: Option<Object<Delivery>>,
}

impl<'a> Driver<'a> {
    fn new(policy: &'a [u8], request: &'a [u8]) -> Self {
        let register = Register::Confirmed(None);
        Self {
            policy,
            request,
            writer: Writer::restore(policy, REVIEWER, None, &register),
            register,
            events: Vec::new(),
            stored: None,
            displayed: None,
        }
    }

    fn staging() -> Self {
        Self::new(POLICY, ENVIRONMENT)
    }

    fn restart(&mut self) {
        let saved = self.writer.record.take();
        self.writer = Writer::restore(self.policy, REVIEWER, saved, &self.register);
    }

    fn review(&mut self) -> Option<Arc<Approval>> {
        self.review_displaying(review_delivery(self.policy))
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

    fn consume(&mut self, grant: &Arc<Approval>) -> bool {
        if !self
            .writer
            .consume(&mut self.register, grant, CALLER, self.request)
        {
            return false;
        }
        self.events.push(Consumed);
        true
    }

    fn confirm(&mut self) {
        assert!(self.register.confirm(&self.writer.record));
        self.events.push(Confirmed);
    }

    fn check_confirmation(&self, result: Option<Outcome>) {
        let Register::Confirmed(Some(record)) = &self.register else {
            panic!("missing independent confirmation")
        };
        assert!(self.displayed.as_ref() == Some(record.delivery.as_ref()));
        assert_eq!(record.sequence, 1);
        assert_eq!(record.result, result);
        assert!(self.writer.record.as_ref() == Some(record));
    }

    fn read(&mut self) -> bool {
        self.writer.read(&self.register, |selected| {
            self.events.push(Read);
            let delivery = review_delivery(self.policy);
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
}

#[test]
fn t08_each_scope_requires_exact_review_and_one_confirmed_consumption() {
    // Even a matching display cannot turn a preview-only match into a grant.
    let repository = review_delivery(&review_policy("repository"));
    assert!(
        Driver::new(POLICY, REPOSITORY)
            .review_displaying(repository)
            .is_none()
    );
    for (scope, request) in [("repository", REPOSITORY), ("environment", ENVIRONMENT)] {
        let policy = review_policy(scope);
        let mut run = Driver::new(&policy, request);
        let other = if scope == "repository" {
            "environment"
        } else {
            "repository"
        };
        assert!(
            run.review_displaying(review_delivery(&review_policy(other)))
                .is_none()
        );
        let mut stale = review_delivery(&policy);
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
