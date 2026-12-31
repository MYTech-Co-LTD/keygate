use super::*;
use std::mem;

const UPGRADED: u64 = FORMAT + 1;
const UNREGISTERED: Standing = Standing {
    registered: false,
    retired: true,
};
const UNCONFIRMED_END: Standing = Standing {
    registered: true,
    retired: false,
};

impl<'a> Driver<'a> {
    // The upgrade or the uninstall stops the running instance first. The
    // test keeps it to check that it can neither send nor resume.
    fn freeze(&mut self) -> Writer<'a> {
        self.writer.freeze();
        self.replace()
    }

    // Replace the running instance. The returned instance is the previous
    // one, which may still hold material or an unsaved reply.
    fn replace(&mut self) -> Writer<'a> {
        let next = self.instance();
        mem::replace(&mut self.writer, next)
    }
}

// A stopped instance keeps no way to write, whatever it holds or receives.
// No step below asks for its status first. A refused proposal is tried
// before the material the instance may still hold.
fn check_stopped(
    previous: &mut Writer<'_>,
    register: &mut Register,
    policy: &[u8],
    old: &Arc<Approval>,
    delayed: Option<Reply>,
) {
    let displayed: Object<Delivery> =
        serde_json::from_value(review_delivery(policy, "repository")).unwrap();
    let saved = register.clone();
    assert!(
        previous
            .approve(register, REVIEWER, REPOSITORY, &displayed)
            .is_none()
    );
    assert!(previous.handoff(register).is_none());
    if let Some(reply) = delayed {
        assert!(!previous.accept(reply));
    }
    assert!(!previous.commit_consumption(register));
    assert!(!previous.commit_migration(register));
    assert!(!previous.read(register, |_: &Object<Source>| -> Sample {
        panic!("a stopped instance read material")
    }));
    assert!(!previous.save(register));
    assert!(!previous.begin_consumption(register, old, CALLER, ENVIRONMENT));
    assert!(!previous.replace_policy(register, POLICY));
    assert!(!previous.begin_migration(register));
    assert_eq!(previous.status(register), Status::Stopped);
    assert!(*register == saved);
}

// An upgrade stops the build that sent one staging write whose reply has
// not arrived. The driver has or has not verified the new registration.
fn upgrading<'a>(
    policy: &'a [u8],
    standing: Standing,
) -> (Driver<'a>, Arc<Approval>, Store, Vec<Event>) {
    let mut run = Driver::new(policy, ENVIRONMENT, "environment");
    let old = run.start();
    let delayed = run.send(Outcome::NotApplied);
    let before = run.writer.store.clone();
    run.build = UPGRADED;
    run.standing = standing;
    let mut previous = run.freeze();
    check_stopped(
        &mut previous,
        &mut run.register,
        run.policy,
        &old,
        Some(delayed),
    );
    run.restart();
    (run, old, before, vec![Consumed, Confirmed, Read, Handoff])
}

// The migration changes only the format and the commit number.
fn check_migrated(pending: &Snapshot, before: &Store) {
    let previous = before.snapshot().unwrap();
    assert_eq!(pending.format, UPGRADED);
    assert_eq!(pending.commit_id, previous.commit_id + 1);
    assert_eq!(pending.installation, previous.installation);
    assert_eq!(pending.policy_generation, previous.policy_generation);
    assert!(pending.policy == previous.policy);
    assert!(pending.attempts == previous.attempts);
    assert_eq!(pending.attempts.len(), 1);
    assert_eq!(pending.attempts[0].result, None);
}

// After verification the service runs again. The earlier destination is
// still reserved. Another destination needs a fresh approval.
fn check_resumed(run: &mut Driver<'_>, old: &Arc<Approval>, before: &Store, expected: &[Event]) {
    let staging = &before.snapshot().unwrap().attempts[0].key.delivery;
    let displayed: Object<Delivery> =
        serde_json::from_value(review_delivery(run.policy, "repository")).unwrap();
    assert_eq!(
        run.writer.status_at(&run.register, staging),
        Status::Unknown
    );
    assert!(!run.writer.available(&run.register, staging));
    assert_eq!(
        run.writer.status_at(&run.register, &displayed),
        Status::Available
    );
    run.request = REPOSITORY;
    run.scope = "repository";
    let grant = run.review().unwrap();
    assert!(!run.consume(old));
    assert!(run.consume(&grant));
    run.confirm();
    let records = run.writer.store.snapshot().unwrap().attempts.clone();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].result, None);
    assert!(records[0].key.delivery.as_ref() == staging.as_ref());
    assert_eq!(records[1].key.sequence, 1);
    assert_ne!(records[0].key.attempt_id, records[1].key.attempt_id);
    assert_ne!(records[0].key.operation_id, records[1].key.operation_id);
    assert!(records[1].result.is_none());
    let reply = run.send(Outcome::Applied);
    assert!(run.writer.accept(reply));
    assert!(run.writer.save(&mut run.register));
    run.confirm();
    run.restart();
    assert_eq!(
        run.writer.status_at(&run.register, staging),
        Status::Unknown
    );
    assert!(!run.consume(old) && !run.consume(&grant));
    assert!(!run.read() && run.handoff().is_none());
    assert_eq!(
        run.writer.status(&run.register),
        Status::Known(Outcome::Applied)
    );
    let mut complete = expected.to_vec();
    complete.extend([Consumed, Confirmed, Read, Handoff, Write, Confirmed]);
    run.check_observations(&complete);
}

#[test]
fn t33_upgrade_stops_writes_until_one_instance_and_current_records_are_verified() {
    let policy = review_policy(&["environment", "repository"]);
    assert!(
        Driver::new(&policy, REPOSITORY, "repository")
            .review()
            .is_some()
    );

    // It is unclear whether the previous instance has stopped. The driver
    // stops it first and only then starts another instance.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let old = run.start();
    assert!(run.read());
    assert!(matches!(
        run.writer.live.as_ref().unwrap().step,
        Step::Loaded(_)
    ));
    let before = run.writer.store.clone();
    run.standing = UNCONFIRMED_END;
    let mut previous = run.freeze();
    let events = [Consumed, Confirmed, Read];
    check_stopped(&mut previous, &mut run.register, run.policy, &old, None);
    run.expect_recovery_stop(&old, &events);
    // Only the driver can establish that it can no longer send. Whatever it
    // establishes later, the earlier instance stays stopped.
    run.standing = VERIFIED;
    check_stopped(&mut previous, &mut run.register, run.policy, &old, None);
    run.restart();
    run.expect_blocked(&old, Status::Unknown, &events);
    run.expect_reserved(&old, &events);
    check_resumed(&mut run, &old, &before, &events);

    // The previous instance has registered a consumption but not landed it.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let grant = run.review().unwrap();
    assert!(run.begin_consumption(&grant));
    assert!(run.register.mark());
    let empty = run.writer.store.clone();
    assert!(empty.attempt().is_none());
    run.standing = UNCONFIRMED_END;
    let mut previous = run.freeze();
    assert!(!previous.commit_consumption(&run.register));
    check_stopped(&mut previous, &mut run.register, run.policy, &grant, None);
    run.expect_recovery_stop(&grant, &[]);
    assert!(run.writer.store == empty);

    // Re-registration failed. Nothing is migrated.
    let (mut run, old, before, events) = upgrading(&policy, UNREGISTERED);
    assert!(!run.writer.begin_migration(&mut run.register));
    run.expect_recovery_stop(&old, &events);
    assert!(run.writer.store == before);

    // A build may not skip a format, even when everything else is verified.
    let (mut run, old, before, events) = upgrading(&policy, VERIFIED);
    run.build = UPGRADED + 1;
    run.restart();
    run.expect_stopped(&old, &events);
    assert!(!run.writer.begin_migration(&mut run.register));
    assert!(run.writer.store == before);

    // Registration succeeds. The record still has the previous format.
    let (mut run, old, before, events) = upgrading(&policy, VERIFIED);
    run.expect_stopped(&old, &events);
    assert!(run.writer.begin_migration(&mut run.register));
    assert!(!run.writer.begin_migration(&mut run.register));
    // Nothing lands before the register marks the change in progress.
    assert!(!run.writer.commit_migration(&run.register));
    assert!(run.writer.store == before);
    run.expect_stopped(&old, &events);
    assert!(run.register.mark());
    assert!(!run.register.mark());
    let pending = run.pending();
    check_migrated(&pending, &before);
    assert!(run.writer.store == before);
    run.expect_stopped(&old, &events);
    assert!(run.writer.commit_migration(&run.register));
    assert!(!run.writer.commit_migration(&run.register));
    assert!(run.writer.store.snapshot() == Some(&pending));
    run.expect_stopped(&old, &events);
    run.confirm();
    let mut expected = events.clone();
    expected.push(Confirmed);
    run.expect_blocked(&old, Status::Unknown, &expected);
    run.restart();
    run.expect_blocked(&old, Status::Unknown, &expected);
    check_resumed(&mut run, &old, &before, &expected);

    // The registration is lost after the register marked the migration.
    let (mut run, old, before, events) = upgrading(&policy, VERIFIED);
    assert!(run.writer.begin_migration(&mut run.register));
    assert!(run.register.mark());
    let pending = run.pending();
    run.standing = UNREGISTERED;
    let mut previous = run.freeze();
    assert!(!previous.commit_migration(&run.register));
    check_stopped(&mut previous, &mut run.register, run.policy, &old, None);
    assert!(run.writer.store == before);
    run.expect_stopped(&old, &events);
    run.standing = VERIFIED;
    run.restart();
    run.expect_stopped(&old, &events);
    assert!(run.pending() == pending && run.writer.store == before);

    // Registration begun but never marked in progress.
    let (mut run, old, before, events) = upgrading(&policy, VERIFIED);
    assert!(run.writer.begin_migration(&mut run.register));
    let Register::Registering(intent) = run.register.clone() else {
        panic!("missing registration")
    };
    check_migrated(&intent, &before);
    assert!(!run.writer.commit_migration(&run.register));
    assert!(run.writer.store == before);
    run.expect_stopped(&old, &events);
    run.restart();
    assert!(run.register == Register::Registering(intent));
    assert!(run.writer.store == before);
    assert!(!run.writer.commit_migration(&run.register));
    assert!(!run.writer.begin_migration(&mut run.register));
    run.expect_stopped(&old, &events);
    run.restart();
    run.expect_stopped(&old, &events);

    // Marked in progress. The local replacement never landed.
    let (mut run, old, before, events) = upgrading(&policy, VERIFIED);
    assert!(run.writer.begin_migration(&mut run.register));
    assert!(run.register.mark());
    assert!(!run.register.mark());
    let pending = run.pending();
    check_migrated(&pending, &before);
    assert!(run.writer.store == before);
    assert!(!run.acknowledge(&pending));
    run.restart();
    assert!(run.pending() == pending);
    assert!(run.writer.store == before);
    assert!(!run.writer.commit_migration(&run.register));
    assert!(!run.writer.begin_migration(&mut run.register));
    run.expect_stopped(&old, &events);
    run.restart();
    run.expect_stopped(&old, &events);

    // The replacement landed. Its confirmation was interrupted.
    let (mut run, old, before, events) = upgrading(&policy, VERIFIED);
    assert!(run.writer.begin_migration(&mut run.register));
    assert!(run.register.mark());
    let pending = run.pending();
    assert!(run.writer.commit_migration(&run.register));
    assert!(!run.writer.commit_migration(&run.register));
    assert!(run.writer.store.snapshot() == Some(&pending));
    run.restart();
    run.expect_stopped(&old, &events);
    // A late receipt completes the register without independent evidence.
    assert!(run.acknowledge(&pending));
    let mut confirmed = events.clone();
    confirmed.push(Confirmed);
    run.expect_stopped(&old, &confirmed);
    run.restart();
    run.expect_stopped(&old, &confirmed);
    // Only now are the unique instance and the latest records verified.
    run.evidence = Some(Evidence(pending.clone()));
    run.restart();
    run.expect_blocked(&old, Status::Unknown, &confirmed);
    run.restart();
    run.expect_blocked(&old, Status::Unknown, &confirmed);
    let repository: Object<Delivery> =
        serde_json::from_value(review_delivery(&policy, "repository")).unwrap();
    assert_eq!(
        run.writer.status_at(&run.register, &repository),
        Status::Available
    );

    // The stopped build cannot operate the migrated record or undo it.
    let mut copy = run.register.clone();
    let mut older = Writer::restore(
        &policy,
        REVIEWER,
        FORMAT,
        run.writer.store.clone(),
        &copy,
        run.evidence.as_ref(),
        VERIFIED,
    );
    assert_eq!(older.status(&copy), Status::Stopped);
    assert!(!older.begin_migration(&mut copy));
    assert!(older.store == run.writer.store && copy == run.register);

    // Rolling both records back cannot release the earlier state.
    let current = run.writer.store.clone();
    let registered = run.register.clone();
    run.writer.store = before.clone();
    run.register = Register::Confirmed(before.snapshot().unwrap().clone());
    run.expect_recovery_stop(&old, &confirmed);
    run.evidence = None;
    run.restart();
    run.expect_recovery_stop(&old, &confirmed);
    run.writer.store = current;
    run.register = registered;
    run.evidence = Some(Evidence(pending.clone()));
    run.restart();
    run.expect_blocked(&old, Status::Unknown, &confirmed);
    run.check_observations(&confirmed);

    // Two destinations are reserved when the record is migrated.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let staging = run.start();
    run.send(Outcome::NotApplied);
    run.restart();
    run.request = REPOSITORY;
    run.scope = "repository";
    let other = run.review().unwrap();
    assert!(run.consume(&other));
    run.confirm();
    run.send(Outcome::NotApplied);
    let events = [
        Consumed, Confirmed, Read, Handoff, Consumed, Confirmed, Read, Handoff,
    ];
    let before = run.writer.store.clone();
    let reserved = before.snapshot().unwrap().attempts.clone();
    assert_eq!(reserved.len(), 2);
    let places = [
        reserved[0].key.delivery.clone(),
        reserved[1].key.delivery.clone(),
    ];
    assert!(reserved.iter().all(|r| r.result.is_none()));
    run.build = UPGRADED;
    run.freeze();
    run.restart();
    run.expect_stopped(&other, &events);
    assert!(run.writer.begin_migration(&mut run.register));
    assert!(run.register.mark());
    let pending = run.pending();
    assert_eq!(pending.format, UPGRADED);
    assert!(pending.attempts == reserved);
    assert!(run.writer.commit_migration(&run.register));
    run.expect_stopped(&other, &events);
    run.confirm();
    let mut migrated = events.to_vec();
    migrated.push(Confirmed);
    run.restart();
    for place in &places {
        assert_eq!(run.writer.status_at(&run.register, place), Status::Unknown);
        assert!(!run.writer.available(&run.register, place));
    }
    assert!(run.review().is_none());
    assert!(!run.consume(&staging) && !run.consume(&other));
    assert!(!run.read() && run.handoff().is_none());
    run.check_observations(&migrated);
}

#[test]
fn t34_uninstall_with_an_unknown_attempt_preserves_records_and_sends_nothing() {
    let policy = review_policy(&["environment", "repository"]);
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let old = run.start();
    let delayed = run.send(Outcome::Applied);
    let events = [Consumed, Confirmed, Read, Handoff, Write];

    // Uninstall. The pending record, its register entry and the evidence stay.
    let preserved = run.writer.store.clone();
    let registered = run.register.clone();
    let evidence = run.evidence.clone();
    assert_eq!(preserved.snapshot().unwrap().attempts[0].result, None);
    run.standing = UNREGISTERED;
    let mut previous = run.freeze();
    check_stopped(
        &mut previous,
        &mut run.register,
        run.policy,
        &old,
        Some(delayed),
    );
    assert!(
        run.writer.store == preserved && run.register == registered && run.evidence == evidence
    );
    run.expect_recovery_stop(&old, &events);

    // Reinstall as another installation. Nothing proves that it is the first.
    let fresh = Snapshot {
        installation: INSTALLATION + 1,
        commit_id: 0,
        format: FORMAT,
        policy_generation: 1,
        policy: Arc::from(policy.as_slice()),
        attempts: Vec::new(),
    };
    run.writer.store = Store::Present(fresh.clone());
    run.register = Register::Confirmed(fresh.clone());
    run.standing = VERIFIED;
    run.expect_recovery_stop(&old, &events);
    run.evidence = None;
    run.restart();
    run.expect_recovery_stop(&old, &events);

    // Reinstall the preserved history. The earlier destination stays reserved.
    run.writer.store = preserved.clone();
    run.register = registered.clone();
    run.evidence = evidence.clone();
    run.restart();
    run.expect_blocked(&old, Status::Unknown, &events);
    run.expect_reserved(&old, &events);
    assert!(
        run.writer.store == preserved && run.register == registered && run.evidence == evidence
    );
    let repository: Object<Delivery> =
        serde_json::from_value(review_delivery(&policy, "repository")).unwrap();
    assert_eq!(
        run.writer.status_at(&run.register, &repository),
        Status::Available
    );
    run.check_observations(&events);

    // The instance has not stopped first. It still holds the sample it read,
    // or it waits for a reply. The driver stops it before anything else. A
    // stopped instance never resumes. Only a new instance continues.
    for waiting in [false, true] {
        let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
        let old = run.start();
        let mut events = vec![Consumed, Confirmed];
        let mut delayed = None;
        if waiting {
            delayed = Some(run.send(Outcome::Applied));
            events.extend([Read, Handoff, Write]);
        } else {
            assert!(run.read());
            events.push(Read);
        }
        let held = run.writer.store.clone();
        run.standing = UNREGISTERED;
        let mut previous = run.freeze();
        check_stopped(&mut previous, &mut run.register, run.policy, &old, delayed);
        assert!(run.writer.store == held);
        run.expect_stopped(&old, &events);
        run.standing = VERIFIED;
        run.restart();
        run.expect_blocked(&old, Status::Unknown, &events);
        run.expect_reserved(&old, &events);
    }

    // Without an unknown attempt the same verified reinstall is available.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let unused = run.review().unwrap();
    run.standing = UNREGISTERED;
    let mut previous = run.freeze();
    check_stopped(&mut previous, &mut run.register, run.policy, &unused, None);
    run.expect_recovery_stop(&unused, &[]);
    run.standing = VERIFIED;
    run.restart();
    assert_eq!(run.writer.status(&run.register), Status::Available);
    assert!(!run.consume(&unused));
    assert!(run.review().is_some());
    run.check_observations(&[]);
}
