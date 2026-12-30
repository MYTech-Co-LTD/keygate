use super::*;
use crate::{Decision, preview};
use serde_json::{Value, json};

const POLICY: &[u8] = include_bytes!("../../examples/policy.json");
const REQUEST: &[u8] = include_bytes!("../../examples/environment.json");
const CALLER: &str = "build-helper";
const REVIEWER: &str = "operator";

fn json_document(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

#[test]
fn only_the_designated_independent_reviewer_can_approve_a_review_rule() {
    let session = Session::new(POLICY, REVIEWER);
    for reviewer in [CALLER, "another-operator", ""] {
        assert!(session.approve(reviewer, REQUEST).is_none());
    }
    for ineligible in [
        include_bytes!("../../examples/repository.json").as_slice(),
        include_bytes!("../../examples/denied.json").as_slice(),
        b"{}",
    ] {
        assert!(session.approve(REVIEWER, ineligible).is_none());
    }
    for reviewer in [CALLER, "invalid reviewer", ""] {
        let bad = Session::new(POLICY, reviewer);
        assert!(bad.approve(reviewer, REQUEST).is_none());
    }

    let approval = session
        .approve(REVIEWER, REQUEST)
        .expect("independent review");
    assert!(session.approve(REVIEWER, REQUEST).is_none());
    assert!(session.begin(&approval, REVIEWER, REQUEST).is_none());
    let reformatted = serde_json::to_vec(&json_document(REQUEST)).unwrap();
    assert_ne!(reformatted, REQUEST);
    assert!(session.begin(&approval, CALLER, &reformatted).is_some());
    assert!(session.begin(&approval, CALLER, REQUEST).is_none());
}

#[test]
fn another_eligible_delivery_cannot_use_the_approval() {
    for (pointer, replacement) in [
        ("/source/alias", json!("another")),
        ("/source/revision", json!(8)),
        ("/target/repository_id", json!(42002)),
        ("/target/repository", json!("orchard-demo/another")),
        ("/target/environment", json!("production")),
        ("/target/name", json!("OTHER_TOKEN")),
        (
            "/target",
            json_document(include_bytes!("../../examples/repository.json"))["target"].clone(),
        ),
    ] {
        let mut change = json_document(REQUEST);
        *change.pointer_mut(pointer).unwrap() = replacement;
        let mut policy = json_document(POLICY);
        policy["rules"][0]["decision"] = json!("review");
        policy["rules"][0]["delivery"] = change.clone();
        let policy = serde_json::to_vec(&policy).unwrap();
        let other = serde_json::to_vec(&change).unwrap();
        assert_eq!(preview(&policy, &other), Decision::Review);
        assert_eq!(preview(&policy, REQUEST), Decision::Review);

        let session = Session::new(&policy, REVIEWER);
        let approval = session.approve(REVIEWER, REQUEST).unwrap();
        assert!(
            session.begin(&approval, CALLER, &other).is_none(),
            "{pointer}"
        );
        assert!(session.begin(&approval, CALLER, REQUEST).is_some());
    }
}

#[test]
fn rechecks_the_bounded_preview_and_rejects_foreign_handles() {
    let local = Session::new(POLICY, REVIEWER);
    let other = Session::new(POLICY, REVIEWER);
    let approval = local.approve(REVIEWER, REQUEST).unwrap();
    let foreign = other.approve(REVIEWER, REQUEST).unwrap();
    assert!(local.begin(&foreign, CALLER, REQUEST).is_none());
    assert!(other.begin(&approval, CALLER, REQUEST).is_none());

    let mut oversized = REQUEST.to_vec();
    oversized.resize(crate::MAX_REQUEST_BYTES + 1, b' ');
    assert!(local.begin(&approval, CALLER, &oversized).is_none());
    for (pointer, change) in [
        ("/source/tenant", json!("another")),
        ("/source/project", json!("another")),
        ("/operation", json!("other")),
    ] {
        let mut wrong = json_document(REQUEST);
        *wrong.pointer_mut(pointer).unwrap() = change;
        let bytes = serde_json::to_vec(&wrong).unwrap();
        assert!(local.begin(&approval, CALLER, &bytes).is_none());
    }
    for key in [
        "approved",
        "principal",
        "reviewer",
        "expires_at",
        "approval",
    ] {
        let mut forged = json_document(REQUEST);
        forged[key] = json!(true);
        let bytes = serde_json::to_vec(&forged).unwrap();
        assert!(local.begin(&approval, CALLER, &bytes).is_none());
        assert!(
            Session::new(POLICY, REVIEWER)
                .approve(REVIEWER, &bytes)
                .is_none()
        );
    }
    assert!(local.begin(&approval, CALLER, REQUEST).is_some());
    assert!(other.begin(&foreign, CALLER, REQUEST).is_some());
}

#[test]
fn independent_tenants_and_projects_can_review_the_same_destination() {
    for field in ["tenant", "project"] {
        let mut policy = json_document(POLICY);
        policy["context"][field] = json!("pear");
        for rule in policy["rules"].as_array_mut().unwrap() {
            rule["delivery"]["source"][field] = json!("pear");
        }
        let request = serde_json::to_vec(&policy["rules"][1]["delivery"]).unwrap();
        let policy = serde_json::to_vec(&policy).unwrap();
        let first = Session::new(POLICY, REVIEWER);
        let second = Session::new(&policy, REVIEWER);
        let a = first.approve(REVIEWER, REQUEST).unwrap();
        let b = second.approve(REVIEWER, &request).unwrap();
        assert!(!second.revoke(REVIEWER, &a));
        assert!(second.begin(&a, CALLER, &request).is_none());
        assert!(first.begin(&b, CALLER, REQUEST).is_none());
        let pending = first.begin(&a, CALLER, REQUEST).unwrap();
        assert!(first.report(&pending, None));
        let independent = second.begin(&b, CALLER, &request).unwrap();
        assert!(second.report(&independent, Some(Outcome::Applied)));
        assert!(!first.reconcile(REVIEWER, &independent, Outcome::Applied));
        assert!(first.approve(REVIEWER, REQUEST).is_none());
    }
}

#[test]
fn changing_the_principal_requires_another_review_even_for_the_same_delivery() {
    let mut policy = json_document(POLICY);
    let other = "another-helper";
    policy["context"]["principal"] = json!(other);
    policy["rules"][1]["principal"] = json!(other);
    let policy = serde_json::to_vec(&policy).unwrap();
    let session = Session::new(POLICY, REVIEWER);
    let old = session.approve(REVIEWER, REQUEST).unwrap();
    assert!(session.begin(&old, other, REQUEST).is_none());
    session.replace_policy(&policy);
    assert!(session.begin(&old, CALLER, REQUEST).is_none());
    assert!(session.begin(&old, other, REQUEST).is_none());
    let new = session.approve(REVIEWER, REQUEST).unwrap();
    assert!(session.begin(&new, CALLER, REQUEST).is_none());
    assert!(session.begin(&new, other, REQUEST).is_some());
}

#[test]
fn the_deadline_is_exclusive_and_time_cannot_revive_an_approval() {
    for (elapsed, allowed) in [(0, true), (29, true), (30, false), (31, false)] {
        let session = Session::new(POLICY, REVIEWER);
        assert!(session.advance_to(12));
        let id = session.approve(REVIEWER, REQUEST).unwrap();
        assert!(session.advance_to(12 + elapsed));
        assert!(!session.advance_to(11));
        assert_eq!(session.begin(&id, CALLER, REQUEST).is_some(), allowed);
        if !allowed {
            let fresh = session.approve(REVIEWER, REQUEST).unwrap();
            assert!(session.begin(&id, CALLER, REQUEST).is_none());
            assert!(session.begin(&fresh, CALLER, REQUEST).is_some());
        }
    }
}

#[test]
fn a_deadline_must_fit_the_clock_without_wrapping() {
    let session = Session::new(POLICY, REVIEWER);
    assert!(session.advance_to(u64::MAX - 30));
    let id = session.approve(REVIEWER, REQUEST).unwrap();
    assert!(session.advance_to(u64::MAX));
    assert!(session.begin(&id, CALLER, REQUEST).is_none());
    assert!(session.approve(REVIEWER, REQUEST).is_none());
}

#[test]
fn revocation_only_affects_the_active_approval() {
    let session = Session::new(POLICY, REVIEWER);
    let old = session.approve(REVIEWER, REQUEST).unwrap();
    assert!(!session.revoke(CALLER, &old));
    assert!(session.revoke(REVIEWER, &old));
    assert!(!session.revoke(REVIEWER, &old));
    assert!(session.begin(&old, CALLER, REQUEST).is_none());

    let fresh = session.approve(REVIEWER, REQUEST).unwrap();
    assert!(!session.revoke(REVIEWER, &old));
    assert!(session.begin(&old, CALLER, REQUEST).is_none());
    assert!(session.begin(&fresh, CALLER, REQUEST).is_some());
    assert!(!session.revoke(REVIEWER, &fresh));
}

#[test]
fn policy_replacement_retires_approvals_even_if_the_same_policy_returns() {
    let session = Session::new(POLICY, REVIEWER);
    let original = session.approve(REVIEWER, REQUEST).unwrap();
    session.replace_policy(POLICY);
    assert!(session.begin(&original, CALLER, REQUEST).is_none());
    let replacement = session.approve(REVIEWER, REQUEST).unwrap();
    session.replace_policy(b"{}");
    assert!(session.approve(REVIEWER, REQUEST).is_none());
    session.replace_policy(POLICY);
    assert!(session.begin(&replacement, CALLER, REQUEST).is_none());
    let fresh = session.approve(REVIEWER, REQUEST).unwrap();
    assert!(session.begin(&fresh, CALLER, REQUEST).is_some());
}

fn start(session: &Session<'_>) -> (Arc<Approval>, Arc<Attempt>) {
    let approval = session.approve(REVIEWER, REQUEST).unwrap();
    let attempt = session.begin(&approval, CALLER, REQUEST).unwrap();
    (approval, attempt)
}

#[test]
fn known_outcomes_are_final_and_never_restore_the_approval() {
    for outcome in [Outcome::Applied, Outcome::NotApplied] {
        let session = Session::new(POLICY, REVIEWER);
        let (approval, attempt) = start(&session);
        assert!(session.report(&attempt, Some(outcome)));
        assert!(!session.report(&attempt, None));
        assert!(!session.reconcile(REVIEWER, &attempt, outcome));
        assert_eq!(session.result(&attempt), Some(outcome));
        assert!(session.begin(&approval, CALLER, REQUEST).is_none());
        let (_, next) = start(&session);
        assert!(!session.report(&attempt, Some(outcome)));
        assert!(session.report(&next, Some(outcome)));
        assert_eq!(session.result(&attempt), None);
        assert_eq!(session.result(&next), Some(outcome));
    }
}

#[test]
fn uncertain_delivery_requires_reconciliation_before_another_review() {
    for outcome in [Outcome::Applied, Outcome::NotApplied] {
        let session = Session::new(POLICY, REVIEWER);
        let (approval, attempt) = start(&session);

        // No response yet. An operator cannot preempt the outcome.
        assert!(!session.reconcile(REVIEWER, &attempt, outcome));
        assert!(session.advance_to(40));
        session.replace_policy(POLICY);
        assert!(session.approve(REVIEWER, REQUEST).is_none());
        assert!(!session.revoke(REVIEWER, &approval));
        assert!(session.begin(&approval, CALLER, REQUEST).is_none());
        assert_eq!(session.result(&attempt), None);

        // A lost response does not imply that no write occurred.
        assert!(session.report(&attempt, None));
        assert!(!session.report(&attempt, Some(outcome)));
        assert!(!session.reconcile(CALLER, &attempt, outcome));
        assert!(session.advance_to(80));
        session.replace_policy(b"{}");
        session.replace_policy(POLICY);
        assert!(session.approve(REVIEWER, REQUEST).is_none());
        assert!(!session.revoke(REVIEWER, &approval));
        assert!(session.begin(&approval, CALLER, REQUEST).is_none());
        assert_eq!(session.result(&attempt), None);

        assert!(session.reconcile(REVIEWER, &attempt, outcome));
        assert!(!session.reconcile(REVIEWER, &attempt, outcome));
        assert_eq!(session.result(&attempt), Some(outcome));
        assert!(session.begin(&approval, CALLER, REQUEST).is_none());
        let (_, retry) = start(&session);
        assert!(session.report(&retry, None));
        assert!(!session.reconcile(REVIEWER, &attempt, outcome));
        assert!(session.reconcile(REVIEWER, &retry, outcome));
    }
}

#[test]
fn a_foreign_attempt_cannot_report_or_reconcile_the_local_attempt() {
    let session = Session::new(POLICY, REVIEWER);
    let (_, attempt) = start(&session);
    let (_, foreign) = start(&Session::new(POLICY, REVIEWER));
    assert!(!session.report(&foreign, Some(Outcome::Applied)));
    assert!(session.report(&attempt, None));
    assert!(!session.reconcile(REVIEWER, &foreign, Outcome::NotApplied));
    assert!(session.approve(REVIEWER, REQUEST).is_none());
    assert!(session.reconcile(REVIEWER, &attempt, Outcome::Applied));
    assert_eq!(session.result(&foreign), None);
}

// Start the contestants together. Do not depend on which thread runs first.
fn race(count: usize, run: impl Fn(usize) -> bool + Sync) -> Vec<usize> {
    let barrier = std::sync::Barrier::new(count);
    let barrier = &barrier;
    let run = &run;
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..count)
            .map(|i| {
                scope.spawn(move || {
                    barrier.wait();
                    run(i).then_some(i)
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().unwrap())
            .collect()
    })
}

#[test]
fn concurrent_reviews_create_only_one_approval() {
    let session = Session::new(POLICY, REVIEWER);
    let winners = race(8, |_| session.approve(REVIEWER, REQUEST).is_some());
    assert_eq!(winners.len(), 1);
}

#[test]
fn concurrent_consumers_start_exactly_one_attempt() {
    let session = Session::new(POLICY, REVIEWER);
    let approval = session.approve(REVIEWER, REQUEST).unwrap();
    let winners = race(16, |_| session.begin(&approval, CALLER, REQUEST).is_some());
    assert_eq!(winners.len(), 1);
    assert!(session.begin(&approval, CALLER, REQUEST).is_none());
    assert!(session.approve(REVIEWER, REQUEST).is_none());
}

#[test]
fn concurrent_revocation_and_consumption_have_one_winner() {
    let session = Session::new(POLICY, REVIEWER);
    let approval = session.approve(REVIEWER, REQUEST).unwrap();
    let winners = race(2, |i| match i {
        0 => session.revoke(REVIEWER, &approval),
        _ => session.begin(&approval, CALLER, REQUEST).is_some(),
    });
    assert_eq!(winners.len(), 1);
    assert!(session.begin(&approval, CALLER, REQUEST).is_none());
    // A new approval is possible immediately only when revocation won.
    assert_eq!(
        session.approve(REVIEWER, REQUEST).is_some(),
        winners[0] == 0
    );
}

#[test]
fn concurrent_reconciliation_accepts_only_one_outcome() {
    let session = Session::new(POLICY, REVIEWER);
    let (_, attempt) = start(&session);
    assert!(session.report(&attempt, None));
    let outcomes = [Outcome::Applied, Outcome::NotApplied];
    let winners = race(2, |i| session.reconcile(REVIEWER, &attempt, outcomes[i]));
    assert_eq!(winners.len(), 1);
    assert_eq!(session.result(&attempt), Some(outcomes[winners[0]]));
}
