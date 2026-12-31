use super::*;

const UNREGISTERED: Standing = Standing {
    registered: false,
    retired: true,
};
const UNCONFIRMED_END: Standing = Standing {
    registered: true,
    retired: false,
};

// One destination is reserved without a result and another is confirmed as
// not written. No earlier permit can start a handoff, and no step occurs.
fn check_divided(
    run: &mut Driver<'_>,
    staging: &Object<Delivery>,
    repository: &Object<Delivery>,
    events: &[Event],
) {
    assert_eq!(
        run.writer.status_at(&run.register, staging),
        Status::Unknown
    );
    assert!(!run.writer.available(&run.register, staging));
    assert!(
        run.writer
            .approve(&run.register, REVIEWER, ENVIRONMENT, staging)
            .is_none()
    );
    assert_eq!(
        run.writer.status_at(&run.register, repository),
        Status::Known(Outcome::NotApplied)
    );
    assert!(!run.read() && run.handoff().is_none());
    assert!(!run.writer.save(&mut run.register));
    run.check_observations(events);
}

// A stopped writer refuses a proposal, a read and a handoff at each of the
// two destinations, not only at the one whose permit was approved last.
fn check_both_stopped(
    run: &mut Driver<'_>,
    permit: &Arc<Approval>,
    staging: &Object<Delivery>,
    repository: &Object<Delivery>,
    events: &[Event],
) {
    run.expect_stopped(permit, events);
    let image = run.writer.store.clone();
    let registered = run.register.clone();
    for (request, scope, displayed) in [
        (REPOSITORY, "repository", repository),
        (ENVIRONMENT, "environment", staging),
    ] {
        run.request = request;
        run.scope = scope;
        assert!(run.review().is_none());
        assert_eq!(
            run.writer.status_at(&run.register, displayed),
            Status::Stopped
        );
        assert!(!run.read() && run.handoff().is_none());
    }
    assert!(run.writer.store == image && run.register == registered);
    run.check_observations(events);
}

#[test]
fn t15_invalidation_after_the_read_prevents_the_handoff() {
    let policy = review_policy(&["environment", "repository"]);
    let read = [Consumed, Confirmed, Read];

    // The reviewer revokes after the material was read and before the handoff.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let grant = run.start();
    assert!(run.read());
    assert!(run.writer.revoke(REVIEWER, &grant));
    assert!(run.handoff().is_none());
    assert!(!run.read());
    run.expect_reserved(&grant, &read);

    // The registration is lost after the material was read. The driver stops
    // the instance before anything else.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let grant = run.start();
    assert!(run.read());
    let held = run.writer.store.clone();
    run.standing = UNREGISTERED;
    run.writer.freeze();
    assert!(run.handoff().is_none());
    assert!(!run.read());
    assert!(run.writer.store == held);
    run.check_observations(&read);
    run.standing = VERIFIED;
    run.restart();
    run.expect_reserved(&grant, &read);

    // Contact is lost after the handoff. The receiver never answers.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let grant = run.start();
    assert!(run.read());
    let packet = run.handoff().unwrap();
    run.check_packet(&packet);
    let sent = [Consumed, Confirmed, Read, Handoff];
    run.check_observations(&sent);
    run.restart();
    run.expect_reserved(&grant, &sent);
    assert_eq!(run.in_flight.len(), 1);

    // The receiver writes, but contact is lost before its reply arrives. A
    // stopped instance does not take the late reply, neither before nor after
    // a restart.
    let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
    let grant = run.start();
    let lost = run.send(Outcome::Applied);
    let written = [Consumed, Confirmed, Read, Handoff, Write];
    run.writer.freeze();
    assert!(!run.writer.accept(lost.clone()));
    assert!(!run.writer.save(&mut run.register));
    run.restart();
    run.expect_reserved(&grant, &written);
    assert!(!run.writer.accept(lost));
    run.check_observations(&written);
}

#[test]
fn t37_a_verified_restore_keeps_reservations_and_needs_a_new_approval() {
    let policy = review_policy(&["environment", "repository"]);
    let staging: Object<Delivery> =
        serde_json::from_value(review_delivery(&policy, "environment")).unwrap();
    let repository: Object<Delivery> =
        serde_json::from_value(review_delivery(&policy, "repository")).unwrap();
    let mut run = Driver::new(&policy, REPOSITORY, "repository");

    // One destination is confirmed as not written.
    let spent = run.review().unwrap();
    assert!(run.consume(&spent));
    run.confirm();
    let reply = run.send(Outcome::NotApplied);
    assert!(run.writer.accept(reply));
    assert!(run.writer.save(&mut run.register));
    run.confirm();
    let older = run.writer.store.clone();
    let mut events = vec![Consumed, Confirmed, Read, Handoff, Confirmed];
    assert_eq!(
        run.writer.status(&run.register),
        Status::Known(Outcome::NotApplied)
    );

    // Another destination is left without a result. Contact is then lost.
    run.request = ENVIRONMENT;
    run.scope = "environment";
    let unresolved = run.review().unwrap();
    assert!(!run.consume(&spent));
    assert!(run.consume(&unresolved));
    run.confirm();
    assert!(run.read());
    run.handoff();
    events.extend([Consumed, Confirmed, Read, Handoff]);
    run.restart();
    assert_eq!(
        run.writer.status_at(&run.register, &staging),
        Status::Unknown
    );

    // A permit for the confirmed destination is approved, then the instance
    // is interrupted once more before anyone uses it.
    run.request = REPOSITORY;
    run.scope = "repository";
    let unused = run.review().unwrap();
    assert!(!run.consume(&spent) && !run.consume(&unresolved));
    let latest = run.writer.store.clone();
    assert!(
        run.evidence
            .as_ref()
            .is_some_and(|e| e.0 == *latest.snapshot().unwrap())
    );

    // The restore needs the latest record, the registration and the single
    // instance. Each missing part stops every destination.
    let evidence = run.evidence.take();
    run.expect_recovery_stop(&unused, &events);
    check_both_stopped(&mut run, &unused, &staging, &repository, &events);
    run.evidence = Some(Evidence(older.snapshot().unwrap().clone()));
    run.restart();
    check_both_stopped(&mut run, &unused, &staging, &repository, &events);
    run.evidence = evidence;
    for standing in [UNREGISTERED, UNCONFIRMED_END] {
        run.standing = standing;
        run.restart();
        check_both_stopped(&mut run, &unused, &staging, &repository, &events);
    }

    // All three are verified. The earlier destination stays reserved. No
    // earlier permit can start a handoff at the confirmed destination.
    run.standing = VERIFIED;
    run.restart();
    for _ in 0..2 {
        check_divided(&mut run, &staging, &repository, &events);
        for permit in [&spent, &unresolved, &unused] {
            assert!(!run.consume(permit));
        }
        check_divided(&mut run, &staging, &repository, &events);
        run.restart();
    }

    // Only a new approval sends, exactly once. The earlier records stay equal.
    let reserved = run.writer.store.snapshot().unwrap().attempts.clone();
    assert_eq!(reserved.len(), 2);
    run.request = REPOSITORY;
    run.scope = "repository";
    let fresh = run.review().unwrap();
    assert!(!run.consume(&spent) && !run.consume(&unresolved) && !run.consume(&unused));
    assert!(run.consume(&fresh));
    run.confirm();
    let reply = run.send(Outcome::Applied);
    assert!(run.writer.accept(reply));
    assert!(run.writer.save(&mut run.register));
    run.confirm();
    events.extend([Consumed, Confirmed, Read, Handoff, Write, Confirmed]);
    run.restart();
    assert_eq!(
        run.writer.status_at(&run.register, &staging),
        Status::Unknown
    );
    assert!(!run.writer.available(&run.register, &staging));
    assert_eq!(
        run.writer.status_at(&run.register, &repository),
        Status::Known(Outcome::Applied)
    );
    assert!(!run.consume(&fresh) && !run.consume(&unused));
    assert!(!run.read() && run.handoff().is_none());
    let records = run.writer.store.snapshot().unwrap().attempts.clone();
    assert_eq!(records.len(), 3);
    assert!(records[..2] == reserved[..]);
    assert_eq!(records[2].result, Some(Outcome::Applied));
    assert!(records[2].key.delivery.as_ref() == &repository);
    assert_eq!(records[2].key.sequence, 2);
    assert_ne!(records[2].key.attempt_id, reserved[1].key.attempt_id);
    run.check_observations(&events);
}
