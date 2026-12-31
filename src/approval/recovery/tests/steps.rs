use super::*;

// One step of a write, named by the confirmation or event that advances it.
#[derive(Clone)]
enum Action {
    // Land the consumption the register has marked.
    Land,
    // The register confirms a receipt.
    Confirm(Snapshot),
    Read,
    Handoff,
    Accept(Reply),
    Save,
}

// What the instance holds, described without deriving anything on the types
// of the model.
#[derive(Debug, Eq, PartialEq)]
enum Held {
    Nothing,
    Preparing(u64),
    Consumed,
    Loaded(u8),
    Sent,
    Replied(Outcome),
}

impl Writer<'_> {
    // The live step with the identities of its permit and attempt.
    fn held(&self) -> (Held, usize, usize) {
        let Some(live) = &self.live else {
            return (Held::Nothing, 0, 0);
        };
        let step = match &live.step {
            Step::Preparing(snapshot) => Held::Preparing(snapshot.commit_id),
            Step::Consumed => Held::Consumed,
            Step::Loaded(sample) => Held::Loaded(sample.marker),
            Step::Sent => Held::Sent,
            Step::Replied(outcome) => Held::Replied(*outcome),
        };
        (
            step,
            Arc::as_ptr(&live.grant) as usize,
            Arc::as_ptr(&live.attempt) as usize,
        )
    }
}

// The driver's notes about the receiver, in a comparable form.
type Notes = (
    Vec<AttemptKey>,
    Option<(AttemptKey, u8)>,
    Vec<(ReviewTarget, Outcome)>,
);

impl Driver<'_> {
    // Every outstanding handoff, the packet it stored and every finding.
    fn receiver_notes(&self) -> Notes {
        (
            self.in_flight.clone(),
            self.stored
                .as_ref()
                .map(|packet| (packet.key.clone(), packet.sample.marker)),
            self.findings
                .iter()
                .map(|finding| (finding.target.clone(), finding.outcome))
                .collect(),
        )
    }
}

// A reply that names the last attempt in a snapshot, pending or saved.
fn reply_for(snapshot: &Snapshot, outcome: Outcome) -> Reply {
    Reply {
        key: snapshot.attempts.last().unwrap().key.clone(),
        outcome,
    }
}

// Try a step and report whether it advanced anything.
fn advance(run: &mut Driver<'_>, action: Action) -> bool {
    match action {
        Action::Land => run.commit_consumption(),
        Action::Confirm(receipt) => run.acknowledge(&receipt),
        Action::Read => run.read(),
        Action::Handoff => run.handoff().is_some(),
        Action::Accept(reply) => run.writer.accept(reply),
        Action::Save => run.writer.save(&mut run.register),
    }
}

// None of the steps may advance anything or change a record, an observation,
// what the instance holds or the driver's notes about the receiver. The
// count shows that every step was tried.
fn refuse_all(run: &mut Driver<'_>, actions: &[Action]) -> usize {
    let store = run.writer.store.clone();
    let register = run.register.clone();
    let evidence = run.evidence.clone();
    let events = run.events.clone();
    let held = run.writer.held();
    let notes = run.receiver_notes();
    for action in actions {
        assert!(
            !advance(run, action.clone()),
            "a step advanced early, again or late"
        );
        assert!(run.writer.store == store && run.register == register);
        assert!(run.evidence == evidence && run.events == events);
        assert!(run.writer.held() == held);
        assert!(run.receiver_notes() == notes);
    }
    actions.len()
}

#[test]
fn t16_early_repeated_or_late_confirmations_never_advance_a_step() {
    let policy = review_policy(&["environment"]);
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let mut tried = 0;

    let grant = run.review().unwrap();
    assert!(run.begin_consumption(&grant));
    // Registered, not marked. Nothing can land, be read or be saved.
    tried += refuse_all(
        &mut run,
        &[Action::Land, Action::Read, Action::Handoff, Action::Save],
    );
    assert!(run.register.mark());
    let consumption = run.pending();
    let pending_reply = reply_for(&consumption, Outcome::Applied);
    // A receipt is early while the local record still shows the earlier state.
    // A reply naming the pending attempt is early as well.
    tried += refuse_all(
        &mut run,
        &[
            Action::Confirm(consumption.clone()),
            Action::Accept(pending_reply),
            Action::Read,
            Action::Handoff,
            Action::Save,
        ],
    );
    assert!(run.commit_consumption());
    // Landed, not confirmed. A reply is early even when it names this attempt.
    let early = reply_for(run.writer.store.snapshot().unwrap(), Outcome::Applied);
    tried += refuse_all(
        &mut run,
        &[
            Action::Land,
            Action::Read,
            Action::Handoff,
            Action::Save,
            Action::Accept(early.clone()),
        ],
    );
    run.confirm();
    // The receipt is spent. Handing off and taking a reply skip the read.
    tried += refuse_all(
        &mut run,
        &[
            Action::Confirm(consumption.clone()),
            Action::Handoff,
            Action::Save,
            Action::Accept(early.clone()),
        ],
    );
    assert!(run.read());
    tried += refuse_all(
        &mut run,
        &[
            Action::Read,
            Action::Save,
            Action::Confirm(consumption.clone()),
            Action::Accept(early.clone()),
        ],
    );
    let packet = run.handoff().unwrap();
    tried += refuse_all(&mut run, &[Action::Handoff, Action::Save, Action::Land]);
    // Only now does the reply for this attempt belong to the current step.
    let reply = run.receive(packet, Outcome::NotApplied);
    assert!(run.writer.accept(reply.clone()));
    tried += refuse_all(
        &mut run,
        &[Action::Accept(reply.clone()), Action::Read, Action::Handoff],
    );
    assert!(run.writer.save(&mut run.register));
    let result = run.pending();
    // The first receipt is late once a newer change is pending.
    tried += refuse_all(
        &mut run,
        &[
            Action::Save,
            Action::Accept(reply.clone()),
            Action::Confirm(consumption.clone()),
        ],
    );
    run.confirm();
    tried += refuse_all(
        &mut run,
        &[
            Action::Confirm(result.clone()),
            Action::Confirm(consumption.clone()),
            Action::Save,
            Action::Accept(reply.clone()),
        ],
    );
    let first = [Consumed, Confirmed, Read, Handoff, Confirmed];
    // The saved result is the reply of this attempt, not its opposite.
    assert_eq!(
        run.writer.status(&run.register),
        Status::Known(Outcome::NotApplied)
    );
    run.check_observations(&first);

    // A second write at the same destination. The reply and the receipts of
    // the first write are late. They name another operation and attempt.
    run.restart();
    let again = run.review().unwrap();
    assert!(run.begin_consumption(&again));
    assert!(run.register.mark());
    let second = run.pending();
    let pending_reply = reply_for(&second, Outcome::Applied);
    // While the second consumption is pending, the earlier receipts and a
    // reply naming the pending attempt are refused. Only then is the current
    // receipt accepted.
    tried += refuse_all(
        &mut run,
        &[
            Action::Confirm(consumption.clone()),
            Action::Confirm(result.clone()),
            Action::Accept(pending_reply),
            Action::Read,
        ],
    );
    assert!(run.commit_consumption());
    let early = reply_for(run.writer.store.snapshot().unwrap(), Outcome::Applied);
    tried += refuse_all(
        &mut run,
        &[
            Action::Confirm(consumption.clone()),
            Action::Confirm(result.clone()),
            Action::Read,
            Action::Accept(early.clone()),
            Action::Accept(reply.clone()),
        ],
    );
    run.confirm();
    // The second receipt is spent. Handing off, saving and taking a reply
    // skip the read.
    tried += refuse_all(
        &mut run,
        &[
            Action::Confirm(second.clone()),
            Action::Confirm(consumption.clone()),
            Action::Handoff,
            Action::Save,
            Action::Accept(early.clone()),
        ],
    );
    assert!(run.read());
    tried += refuse_all(
        &mut run,
        &[
            Action::Read,
            Action::Accept(early.clone()),
            Action::Accept(reply.clone()),
            Action::Confirm(consumption.clone()),
            Action::Confirm(second.clone()),
        ],
    );
    let packet = run.handoff().unwrap();
    tried += refuse_all(&mut run, &[Action::Handoff, Action::Accept(reply.clone())]);
    let current = run.receive(packet, Outcome::Applied);
    assert!(run.writer.accept(current.clone()));
    tried += refuse_all(
        &mut run,
        &[
            Action::Accept(current.clone()),
            Action::Accept(reply.clone()),
            Action::Read,
            Action::Handoff,
        ],
    );
    assert!(run.writer.save(&mut run.register));
    // While this result is pending, the receipts of the first write and the
    // earlier receipt of this write are late. The current one follows them.
    tried += refuse_all(
        &mut run,
        &[
            Action::Save,
            Action::Accept(current.clone()),
            Action::Accept(reply.clone()),
            Action::Confirm(consumption.clone()),
            Action::Confirm(second.clone()),
            Action::Confirm(result.clone()),
        ],
    );
    let saved = run.pending();
    run.confirm();
    tried += refuse_all(
        &mut run,
        &[
            Action::Confirm(saved),
            Action::Confirm(second),
            Action::Confirm(consumption),
            Action::Save,
            Action::Accept(current.clone()),
            Action::Accept(reply.clone()),
        ],
    );
    let mut both = first.to_vec();
    both.extend([Consumed, Confirmed, Read, Handoff, Write, Confirmed]);
    // Nothing remains to advance for a finished write.
    run.restart();
    tried += refuse_all(
        &mut run,
        &[
            Action::Read,
            Action::Handoff,
            Action::Save,
            Action::Accept(current),
            Action::Accept(reply),
        ],
    );
    assert_eq!(tried, 77);
    assert_eq!(run.in_flight.len(), 0);
    assert_eq!(
        run.writer.status(&run.register),
        Status::Known(Outcome::Applied)
    );
    run.check_observations(&both);
}
