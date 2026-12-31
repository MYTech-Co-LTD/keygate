use super::*;
use ReviewMaterial::*;

const AUDITOR: ReviewAuthority<'static> = ReviewAuthority {
    reviewer: "independent-reviewer",
    tenant: "orchard",
    project: "orders",
};

impl Driver<'_> {
    // Select the reservation from the writer's image, separately from the
    // receiver's finding and the driver's observation of outstanding writes.
    fn selected(&self) -> ReviewTarget {
        let image = self.writer.store.snapshot().unwrap();
        ReviewTarget {
            installation: image.installation,
            key: image.attempts.last().unwrap().key.clone(),
        }
    }

    fn writes_ended(&self, selected: &ReviewTarget) -> Option<WritesEnded> {
        if self
            .in_flight
            .iter()
            .any(|key| key.delivery.overlaps_location(&selected.key.delivery))
            || !self.findings.iter().any(|f| &f.target == selected)
        {
            return None;
        }
        Some(WritesEnded(selected.clone()))
    }

    fn refused(
        &mut self,
        reviewer: &str,
        target: &ReviewTarget,
        material: ReviewMaterial<'_>,
        ended: Option<&WritesEnded>,
    ) {
        let store = self.writer.store.clone();
        let register = self.register.clone();
        let evidence = self.evidence.clone();
        let events = self.events.clone();
        assert!(
            !self
                .writer
                .reconcile(&mut self.register, reviewer, target, material, ended)
        );
        assert!(self.writer.store == store && self.register == register);
        assert!(self.evidence == evidence);
        self.check_observations(&events);
    }

    fn resolve(&mut self, target: &ReviewTarget, finding: &Finding, ended: &WritesEnded) {
        let previous = self.writer.store.snapshot().unwrap().clone();
        let mut expected = previous.clone();
        let record = expected
            .attempts
            .iter_mut()
            .find(|r| r.key == target.key)
            .unwrap();
        assert_eq!(record.result, None);
        record.result = Some(finding.outcome);
        expected.commit_id += 1;
        let mut events = self.events.clone();
        assert!(self.writer.reconcile(
            &mut self.register,
            AUDITOR.reviewer,
            target,
            Independent(finding),
            Some(ended)
        ));
        assert!(self.pending() == expected);
        assert!(self.writer.store.snapshot() == Some(&expected));
        assert!(!self.acknowledge(&previous));
        assert_eq!(
            self.writer.status_at(&self.register, &target.key.delivery),
            Status::Stopped
        );
        assert!(self.review().is_none());
        assert!(!self.read() && self.handoff().is_none());
        self.refused(AUDITOR.reviewer, target, Independent(finding), Some(ended));
        self.check_observations(&events);
        self.confirm();
        events.push(Confirmed);
        assert!(self.register == Register::Confirmed(expected));
        assert_eq!(
            self.writer.status_at(&self.register, &target.key.delivery),
            Status::Known(finding.outcome)
        );
        self.refused(AUDITOR.reviewer, target, Independent(finding), Some(ended));
        assert!(!self.read() && self.handoff().is_none());
        self.check_observations(&events);
    }
}

fn mismatches(original: &ReviewTarget) -> Vec<ReviewTarget> {
    let mut others = Vec::new();
    for part in 0..4 {
        let mut other = original.clone();
        match part {
            0 => other.installation += 1,
            1 => other.key.operation_id += 1,
            2 => other.key.attempt_id += 1,
            _ => other.key.sequence += 1,
        }
        others.push(other);
    }
    for (section, field, value) in [
        ("source", "tenant", Value::from("other-tenant")),
        ("source", "project", "other-project".into()),
        ("source", "alias", "other-source".into()),
        ("source", "revision", 8.into()),
        ("target", "environment", "production".into()),
        ("target", "name", "OTHER_NAME".into()),
        ("target", "repository_id", 42002.into()),
        ("target", "repository", "orchard-demo/renamed".into()),
    ] {
        let mut delivery = review_delivery(POLICY, "environment");
        delivery[section][field] = value;
        let mut other = original.clone();
        other.key.delivery = Arc::new(serde_json::from_value(delivery).unwrap());
        assert!(other.key.delivery.valid() && other != *original);
        others.push(other);
    }
    others
}

#[test]
fn t31_only_independent_exact_and_final_findings_can_release_a_reservation() {
    for outcome in [Outcome::Applied, Outcome::NotApplied] {
        let mut run = Driver::staging();
        let old = run.start();
        let original = run.selected();
        assert!(run.read());
        let packet = run.handoff().unwrap();
        run.writer.authority = Some(AUDITOR);
        run.restart();
        let mut events = vec![Consumed, Confirmed, Read, Handoff];
        run.expect_blocked(&old, Status::Unknown, &events);
        assert!(run.writer.authority.is_none());
        assert!(run.writes_ended(&original).is_none());

        // Even a definitive-looking claim cannot release an outstanding write.
        run.writer.authority = Some(AUDITOR);
        let claim = Finding {
            target: original.clone(),
            outcome,
        };
        run.refused(AUDITOR.reviewer, &original, Independent(&claim), None);
        let late = run.receive(packet, outcome);
        if outcome == Outcome::Applied {
            events.push(Write);
        }
        assert!(!run.writer.accept(late));
        let finding = run.findings.first().unwrap().clone();
        assert!(finding.target == original);
        assert_eq!(finding.outcome, outcome);
        let ended = run.writes_ended(&original).unwrap();
        for authority in [
            None,
            Some(ReviewAuthority {
                reviewer: "other",
                ..AUDITOR
            }),
            Some(ReviewAuthority {
                tenant: "other",
                ..AUDITOR
            }),
            Some(ReviewAuthority {
                project: "other",
                ..AUDITOR
            }),
        ] {
            run.writer.authority = authority;
            run.refused(
                AUDITOR.reviewer,
                &original,
                Independent(&finding),
                Some(&ended),
            );
        }
        for reviewer in [CALLER, REVIEWER, ""] {
            run.writer.authority = Some(ReviewAuthority {
                reviewer,
                ..AUDITOR
            });
            run.refused(reviewer, &original, Independent(&finding), Some(&ended));
        }
        run.writer.authority = Some(AUDITOR);
        for weak in [Name, Timestamp, NewApproval] {
            run.refused(AUDITOR.reviewer, &original, weak, Some(&ended));
        }
        run.refused(AUDITOR.reviewer, &original, Independent(&finding), None);
        for other in mismatches(&original) {
            let wrong = Finding {
                target: other.clone(),
                outcome,
            };
            let unrelated = WritesEnded(other.clone());
            run.refused(
                AUDITOR.reviewer,
                &original,
                Independent(&wrong),
                Some(&ended),
            );
            run.refused(
                AUDITOR.reviewer,
                &original,
                Independent(&finding),
                Some(&unrelated),
            );
            // Agreement between all submitted fields cannot replace the saved record.
            run.refused(
                AUDITOR.reviewer,
                &other,
                Independent(&wrong),
                Some(&unrelated),
            );
        }
        run.expect_blocked(&old, Status::Unknown, &events);
        // The same evidence must not revive a stopped writer, even though
        // the restored copies agree and the authority has been rechecked.
        let evidence = run.evidence.take();
        run.restart();
        run.writer.authority = Some(AUDITOR);
        run.refused(
            AUDITOR.reviewer,
            &original,
            Independent(&finding),
            Some(&ended),
        );
        run.expect_blocked(&old, Status::Stopped, &events);
        run.evidence = evidence;
        run.restart();
        run.writer.authority = Some(AUDITOR);
        run.resolve(&original, &finding, &ended);
        events.push(Confirmed);
        run.restart();
        assert_eq!(run.writer.status(&run.register), Status::Known(outcome));
        assert!(!run.consume(&old));
        assert!(run.review().is_some());
        assert!(!run.consume(&old));
        run.check_observations(&events);
    }
}

#[test]
fn t32_old_events_cannot_change_another_target_or_its_successor() {
    let policy = review_policy(&["environment", "repository"]);
    let third = review_delivery(&policy, "repository");
    let displayed: Object<Delivery> = serde_json::from_value(third).unwrap();
    assert!(
        Driver::new(&policy, REPOSITORY, "repository")
            .review()
            .is_some()
    );

    for same_location in [false, true] {
        let mut run = Driver::new(&policy, ENVIRONMENT, "environment");
        let old = run.start();
        let original = run.selected();
        let delayed = run.send(Outcome::NotApplied);
        let finding = run.findings.first().unwrap().clone();
        let ended = run.writes_ended(&original).unwrap();
        let mut events = vec![Consumed, Confirmed, Read, Handoff];
        run.restart();
        run.expect_blocked(&old, Status::Unknown, &events);
        run.writer.authority = Some(AUDITOR);
        if same_location {
            run.resolve(&original, &finding, &ended);
            events.push(Confirmed);
        } else {
            run.request = REPOSITORY;
            run.scope = "repository";
        }
        let grant = run.review().unwrap();
        // Approval already owns the one operation slot, before consumption.
        run.refused(
            AUDITOR.reviewer,
            &original,
            Independent(&finding),
            Some(&ended),
        );
        assert!(run.consume(&grant));
        run.confirm();
        let current = run.selected();
        assert_ne!(current.key.operation_id, original.key.operation_id);
        assert_ne!(current.key.attempt_id, original.key.attempt_id);
        assert_eq!(current.key.sequence, if same_location { 2 } else { 1 });
        assert!(run.read());
        let packet = run.handoff().unwrap();
        assert_eq!(run.writes_ended(&original).is_none(), same_location);
        events.extend([Consumed, Confirmed, Read, Handoff]);
        let saved = run.writer.store.clone();
        let registered = run.register.clone();
        let records = &saved.snapshot().unwrap().attempts;
        assert_eq!(records.len(), 2);
        assert!(records[0].key == original.key && records[1].key == current.key);
        assert_eq!(
            records[0].result,
            same_location.then_some(Outcome::NotApplied)
        );
        assert_eq!(records[1].result, None);
        let attempt = Arc::clone(&run.writer.live.as_ref().unwrap().attempt);

        for _ in 0..2 {
            assert!(!run.writer.accept(delayed.clone()));
            run.refused(
                AUDITOR.reviewer,
                &original,
                Independent(&finding),
                Some(&ended),
            );
            if same_location {
                // This unrelated request is eligible when idle. No queue exists.
                assert!(
                    run.writer
                        .approve(&run.register, REVIEWER, REPOSITORY, &displayed)
                        .is_none()
                );
            } else {
                assert_eq!(
                    run.writer.status_at(&run.register, &original.key.delivery),
                    Status::Unknown
                );
            }
            run.expect_blocked(&grant, Status::Active, &events);
            assert_eq!(
                run.writer.status_at(&run.register, &current.key.delivery),
                Status::Active
            );
            assert!(run.writer.store == saved && run.register == registered);
            assert!(run.register.current(&saved));
            let live = run.writer.live.as_ref().unwrap();
            assert!(Arc::ptr_eq(&attempt, &live.attempt) && Arc::ptr_eq(&grant, &live.grant));
            assert!(matches!(live.step, Step::Sent));
            let state = run.writer.session.state.lock().unwrap();
            assert!(matches!(&state.phase, Phase::InFlight(id) if Arc::ptr_eq(id, &attempt)));
        }

        if same_location {
            // A restart here would leave the successor unknown. Even with
            // an idle session, the old finding cannot settle the successor.
            let mut restarted = Writer::restore(
                &policy,
                REVIEWER,
                FORMAT,
                saved.clone(),
                &registered,
                run.evidence.as_ref(),
                VERIFIED,
            );
            let mut copy = registered.clone();
            restarted.authority = Some(AUDITOR);
            assert!(!restarted.reconcile(
                &mut copy,
                AUDITOR.reviewer,
                &original,
                Independent(&finding),
                Some(&ended)
            ));
            assert_eq!(restarted.status(&copy), Status::Unknown);
            assert!(restarted.store == saved && copy == registered);
        }
        // Only now does the receiver finish processing the current attempt.
        let reply = run.receive(packet, Outcome::Applied);
        events.push(Write);
        assert!(run.writer.accept(reply));
        assert!(run.writer.save(&mut run.register));
        run.confirm();
        events.push(Confirmed);
        assert!(run.writer.live.is_none());
        assert_eq!(run.writer.session.result(&attempt), Some(Outcome::Applied));
        assert!(run.writer.store.snapshot().unwrap().attempts[0] == records[0]);
        if same_location {
            // No deferred proposal took the slot. A fresh submission can.
            let fresh = run
                .writer
                .approve(&run.register, REVIEWER, REPOSITORY, &displayed)
                .unwrap();
            assert!(run.writer.revoke(REVIEWER, &fresh));
        } else {
            assert_eq!(
                run.writer.status_at(&run.register, &original.key.delivery),
                Status::Unknown
            );
            run.resolve(&original, &finding, &ended);
            events.push(Confirmed);
        }
        run.restart();
        assert_eq!(
            run.writer.status_at(&run.register, &current.key.delivery),
            Status::Known(Outcome::Applied)
        );
        assert!(!run.consume(&grant) && !run.consume(&old));
        assert!(!run.read() && run.handoff().is_none());
        run.check_observations(&events);
    }
}
