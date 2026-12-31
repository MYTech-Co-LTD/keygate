use super::*;
use serde_json::json;

// A fresh policy fixture for one tenant and project. Every delivery is a
// trusted review rule derived by the driver, never from a proposal.
fn policy_for(tenant: &str, project: &str, deliveries: &[Value]) -> Vec<u8> {
    let rules: Vec<Value> = deliveries
        .iter()
        .map(|delivery| {
            json!({
                "principal": CALLER,
                "decision": "review",
                "delivery": delivery,
            })
        })
        .collect();
    serde_json::to_vec(&json!({
        "context": {"tenant": tenant, "project": project, "principal": CALLER},
        "rules": rules,
    }))
    .unwrap()
}

fn changed(mut base: Value, pointer: &str, value: Value) -> Value {
    *base.pointer_mut(pointer).unwrap() = value;
    base
}

fn renamed_source(mut base: Value, tenant: &str, project: &str) -> Value {
    base["source"]["tenant"] = tenant.into();
    base["source"]["project"] = project.into();
    base
}

// Install one service record that holds several tenants' policies. The
// active writer starts with one of them.
fn driver<'a>(
    policies: &[&'a [u8]],
    active: &'a [u8],
    request: &'a [u8],
    scope: &'static str,
) -> Driver<'a> {
    let initial = Snapshot {
        installation: INSTALLATION,
        commit_id: 0,
        format: FORMAT,
        policies: policies
            .iter()
            .map(|policy| policy_entry(policy, 1))
            .collect(),
        attempts: Vec::new(),
    };
    let register = Register::Confirmed(initial.clone());
    let evidence = Some(Evidence(initial.clone()));
    let writer = Writer::restore(
        active,
        REVIEWER,
        FORMAT,
        Store::Present(initial),
        &register,
        evidence.as_ref(),
        VERIFIED,
    );
    Driver {
        policy: active,
        request,
        scope,
        writer,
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

impl<'a> Driver<'a> {
    // Read one sample from the source named by a trusted delivery fixture.
    fn read_delivery(&mut self, delivery: &Value) -> bool {
        self.writer.read(&self.register, |selected| {
            self.events.push(Read);
            let source = serde_json::from_value(delivery["source"].clone()).unwrap();
            assert!(&source == selected);
            Sample { source, marker: 17 }
        })
    }

    // One full send for a delivery whose scope has more than one rule.
    fn send_for(&mut self, delivery: &Value, outcome: Outcome) -> Reply {
        assert!(self.read_delivery(delivery));
        assert!(!self.read_delivery(delivery));
        let packet = self.handoff().unwrap();
        self.receive(packet, outcome)
    }

    // Run the same service for another tenant or project on the same records.
    fn as_tenant(&mut self, policy: &'a [u8], request: &'a [u8]) -> Writer<'a> {
        self.policy = policy;
        self.request = request;
        self.scope = "environment";
        let next = Writer::restore(
            policy,
            REVIEWER,
            self.build,
            self.writer.store.clone(),
            &self.register,
            self.evidence.as_ref(),
            self.standing,
        );
        std::mem::replace(&mut self.writer, next)
    }
}

// A request refused for this tenant leaves no record and no event.
fn refused_request(run: &mut Driver<'_>, delivery: &Value) {
    let displayed: Object<Delivery> = serde_json::from_value(delivery.clone()).unwrap();
    let request = serde_json::to_vec(delivery).unwrap();
    assert!(!run.writer.available(&run.register, &displayed));
    assert!(
        run.writer
            .approve(&run.register, REVIEWER, &request, &displayed)
            .is_none()
    );
    assert!(!run.read() && run.handoff().is_none());
    assert!(run.writer.save(&mut run.register).eq(&false));
}

// The reservation stays unknown and no step advances.
fn expect_unknown(run: &mut Driver<'_>, old: &Arc<Approval>, delivery: &Value, events: &[Event]) {
    assert_eq!(run.writer.status(&run.register), Status::Unknown);
    refused_request(run, delivery);
    assert!(!run.consume(old));
    assert!(!run.read() && run.handoff().is_none());
    assert!(!run.writer.save(&mut run.register));
    run.check_observations(events);
}

#[test]
fn t18_renamed_or_other_tenant_requests_keep_the_reservation() {
    let environment: Value = serde_json::from_slice(ENVIRONMENT).unwrap();
    let alias = changed(environment.clone(), "/source/alias", "other-alias".into());
    let revision = changed(environment.clone(), "/source/revision", 8.into());
    let account = changed(
        environment.clone(),
        "/target/repository",
        "other-owner/orders".into(),
    );
    let repository = changed(
        environment.clone(),
        "/target/repository",
        "orchard-demo/renamed".into(),
    );
    let project = renamed_source(environment.clone(), "orchard", "inventory");
    let tenant = renamed_source(environment.clone(), "cedar", "billing");
    let policy = policy_for(
        "orchard",
        "orders",
        &[
            environment.clone(),
            alias.clone(),
            revision.clone(),
            account.clone(),
            repository.clone(),
        ],
    );
    let project_policy = policy_for("orchard", "inventory", std::slice::from_ref(&project));
    let tenant_policy = policy_for("cedar", "billing", std::slice::from_ref(&tenant));
    let request = serde_json::to_vec(&environment).unwrap();
    let project_request = serde_json::to_vec(&project).unwrap();
    let tenant_request = serde_json::to_vec(&tenant).unwrap();
    let mut run = driver(
        &[&policy, &project_policy, &tenant_policy],
        &policy,
        &request,
        "environment",
    );
    let old = run.review_displaying(environment.clone()).unwrap();
    assert!(run.consume(&old));
    run.confirm();
    let lost = run.send_for(&environment, Outcome::NotApplied);
    assert!(run.writer.accept(lost));
    let events = [Consumed, Confirmed, Read, Handoff];
    run.restart();
    for _ in 0..2 {
        expect_unknown(&mut run, &old, &environment, &events);
        run.restart();
    }
    let preserved = run.writer.store.clone();
    let registered = run.register.clone();
    let evidence = run.evidence.clone();

    // Another alias, revision, receiving account or repository name under
    // the same policy. Each is a fresh request and each is refused.
    for variant in [&alias, &revision, &account, &repository] {
        refused_request(&mut run, variant);
    }
    let displayed: Object<Delivery> = serde_json::from_value(alias.clone()).unwrap();
    assert_eq!(
        run.writer.status_at(&run.register, &displayed),
        Status::Unknown
    );

    // Another project of the same tenant sees none of these records.
    let _ = run.as_tenant(&project_policy, &project_request);
    assert_eq!(
        run.writer.status_at(&run.register, &displayed_of(&project)),
        Status::Available
    );
    refused_request(&mut run, &project);

    // Another tenant sees none of these records either.
    let _ = run.as_tenant(&tenant_policy, &tenant_request);
    assert_eq!(
        run.writer.status_at(&run.register, &displayed_of(&tenant)),
        Status::Available
    );
    refused_request(&mut run, &tenant);

    // Nothing changed the record, the register or the proof extraction.
    assert!(
        run.writer.store == preserved && run.register == registered && run.evidence == evidence
    );
    assert_eq!(preserved.snapshot().unwrap().attempts.len(), 1);

    // Back under the original tenant, the reservation and the spent permit
    // are unchanged.
    let _ = run.as_tenant(&policy, &request);
    assert_eq!(run.writer.status(&run.register), Status::Unknown);
    assert!(!run.consume(&old));
    assert!(!run.read() && run.handoff().is_none());
    run.check_observations(&events);
}

fn displayed_of(delivery: &Value) -> Object<Delivery> {
    serde_json::from_value(delivery.clone()).unwrap()
}

#[test]
fn t19_another_tenant_sees_nothing_and_contends_without_sending() {
    let environment: Value = serde_json::from_slice(ENVIRONMENT).unwrap();
    let repository: Value = serde_json::from_slice(REPOSITORY).unwrap();
    let other_tenant = renamed_source(environment.clone(), "cedar", "billing");
    let policy = policy_for(
        "orchard",
        "orders",
        &[environment.clone(), repository.clone()],
    );
    let other_token = changed(other_tenant.clone(), "/target/name", "OTHER_TOKEN".into());
    let tenant_policy = policy_for("cedar", "billing", std::slice::from_ref(&other_tenant));
    let tenant_policy2 = policy_for("cedar", "billing", &[other_tenant.clone(), other_token]);
    let request = serde_json::to_vec(&environment).unwrap();
    let repository_request = serde_json::to_vec(&repository).unwrap();
    let tenant_request = serde_json::to_vec(&other_tenant).unwrap();
    let mut run = driver(&[&policy, &tenant_policy], &policy, &request, "environment");
    let old = run.start();
    run.send(Outcome::NotApplied);
    let mut events = vec![Consumed, Confirmed, Read, Handoff];
    run.restart();
    run.expect_reserved(&old, &events);
    let preserved = run.writer.store.clone();
    let registered = run.register.clone();
    let evidence = run.evidence.clone();

    // The other tenant queries the location and contends for it. Its view is
    // empty and every answer is the same refusal. Nothing changes.
    let _ = run.as_tenant(&tenant_policy, &tenant_request);
    let displayed: Object<Delivery> = displayed_of(&other_tenant);
    assert_eq!(
        run.writer.status_at(&run.register, &displayed),
        Status::Available
    );
    assert_eq!(run.writer.status(&run.register), Status::Available);
    assert!(
        run.writer
            .approve(&run.register, REVIEWER, &tenant_request, &displayed)
            .is_none()
    );
    assert!(!run.read() && run.handoff().is_none());
    assert!(!run.writer.save(&mut run.register));
    assert_eq!(run.writer.status(&run.register), Status::Available);
    assert!(
        run.writer.store == preserved && run.register == registered && run.evidence == evidence
    );
    assert_eq!(preserved.snapshot().unwrap().attempts.len(), 1);

    // Another tenant's policy cannot replace this tenant's entry.
    assert!(!run.writer.replace_policy(&mut run.register, &policy));
    assert!(
        run.writer.store == preserved && run.register == registered && run.evidence == evidence
    );

    // This tenant's own replacement succeeds although the other tenant holds
    // an unresolved attempt. Only its own policy entry advances.
    assert!(
        run.writer
            .replace_policy(&mut run.register, &tenant_policy2)
    );
    let pending = run.pending();
    let own_entry = pending.policy("cedar", "billing").unwrap();
    assert_eq!(own_entry.generation, 2);
    assert!(own_entry.policy.as_ref() == tenant_policy2.as_slice());
    assert!(
        pending.policy("orchard", "orders").unwrap()
            == preserved
                .snapshot()
                .unwrap()
                .policy("orchard", "orders")
                .unwrap()
    );
    assert!(pending.attempts == preserved.snapshot().unwrap().attempts);
    run.confirm();
    events.push(Confirmed);

    // The original tenant still cannot resend or approve the reserved scope.
    let original = run.as_tenant(&policy, &request);
    drop(original);
    assert_eq!(run.writer.status(&run.register), Status::Unknown);
    assert!(!run.consume(&old));
    assert!(run.review().is_none());
    assert!(!run.read() && run.handoff().is_none());
    run.check_observations(&events);

    // A same-name item at the other scope is a different location. It needs
    // a new approval and writes exactly once.
    run.request = &repository_request;
    run.scope = "repository";
    let fresh = run.review().unwrap();
    assert!(run.consume(&fresh));
    run.confirm();
    let reply = run.send(Outcome::Applied);
    assert!(run.writer.accept(reply));
    assert!(run.writer.save(&mut run.register));
    run.confirm();
    let mut complete = events.clone();
    complete.extend([Consumed, Confirmed, Read, Handoff, Write, Confirmed]);
    run.check_observations(&complete);
    let staging: Object<Delivery> = displayed_of(&environment);
    assert_eq!(
        run.writer.status_at(&run.register, &staging),
        Status::Unknown
    );
    assert!(!run.writer.available(&run.register, &staging));
    assert_eq!(
        run.writer
            .status_at(&run.register, &displayed_of(&repository)),
        Status::Known(Outcome::Applied)
    );

    // The other tenant's own policy entry was the only one replaced. With its
    // unresolved attempt still present, the original tenant cannot replace
    // its own policy. Its reserved scope and record stay unchanged.
    let _ = run.as_tenant(&tenant_policy2, &tenant_request);
    assert_eq!(
        run.writer.status_at(&run.register, &displayed),
        Status::Available
    );
    let before_attempt = run.writer.store.clone();
    let before_register = run.register.clone();
    let before_evidence = run.evidence.clone();
    assert!(!run.writer.replace_policy(&mut run.register, &policy));
    assert!(run.writer.store == before_attempt && run.register == before_register);
    let _ = run.as_tenant(&policy, &request);
    let staging: Object<Delivery> = displayed_of(&environment);
    assert_eq!(
        run.writer.status_at(&run.register, &staging),
        Status::Unknown
    );
    assert!(!run.writer.available(&run.register, &staging));
    assert!(!run.writer.replace_policy(&mut run.register, &policy));
    assert!(
        run.writer.store == before_attempt
            && run.register == before_register
            && run.evidence == before_evidence
    );
}
