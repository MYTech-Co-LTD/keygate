use super::{Decision, preview};
use serde_json::{Value, json};

const POLICY: &[u8] = include_bytes!("../examples/policy.json");
const REPOSITORY: &[u8] = include_bytes!("../examples/repository.json");
const ENVIRONMENT: &[u8] = include_bytes!("../examples/environment.json");
const DENIED: &[u8] = include_bytes!("../examples/denied.json");

fn changed(input: &[u8], pointer: &str, value: Value) -> Vec<u8> {
    let mut doc: Value = serde_json::from_slice(input).unwrap();
    let old = doc
        .pointer_mut(pointer)
        .expect("fixture must contain field");
    assert_ne!(*old, value);
    *old = value;
    serde_json::to_vec(&doc).unwrap()
}

#[test]
fn exact_repository_rule_matches() {
    assert_eq!(preview(POLICY, REPOSITORY), Decision::Match);
}

#[test]
fn environment_rule_requires_review_and_never_inherits_repository_grant() {
    assert_eq!(preview(POLICY, ENVIRONMENT), Decision::Review);
    assert_eq!(preview(POLICY, DENIED), Decision::Deny);
}

#[test]
fn different_principal_or_an_empty_policy_denies() {
    let other = changed(POLICY, "/context/principal", json!("release-helper"));
    let empty = changed(POLICY, "/rules", json!([]));
    assert_eq!(preview(&other, REPOSITORY), Decision::Deny);
    assert_eq!(preview(&empty, ENVIRONMENT), Decision::Deny);
}

#[test]
fn each_binding_is_required_for_a_match() {
    for (field, replacement) in [
        ("/source/tenant", json!("vineyard")),
        ("/source/project", json!("catalog")),
        ("/source/alias", json!("another")),
        ("/source/revision", json!(6)),
        ("/target/repository_id", json!(42002)),
        ("/target/repository", json!("orchard-demo/catalog")),
        ("/target/repository", json!("vineyard-demo/orders")),
        ("/target/name", json!("OTHER_TOKEN")),
    ] {
        let request = changed(REPOSITORY, field, replacement);
        assert_eq!(preview(POLICY, &request), Decision::Deny, "{field}");
    }
}

fn encoded(doc: Value) -> Vec<u8> {
    serde_json::to_vec(&doc).unwrap()
}

fn policy() -> Value {
    serde_json::from_slice(POLICY).unwrap()
}

fn repository() -> Value {
    serde_json::from_slice(REPOSITORY).unwrap()
}

#[test]
fn rejects_fields_that_are_not_in_the_wire_contract() {
    for (pointer, key) in [
        ("", "value"),
        ("", "approved"),
        ("", "principal"),
        ("", "policy"),
        ("/source", "password"),
        ("/target", "endpoint"),
        ("/target", "public_key"),
    ] {
        let mut request = repository();
        request.pointer_mut(pointer).unwrap()[key] = json!("synthetic-marker");
        assert_eq!(
            preview(POLICY, &encoded(request)),
            Decision::Invalid,
            "{key}"
        );
    }
    let mut extra = policy();
    extra["context"]["overrides"] = json!(true);
    assert_eq!(preview(&encoded(extra), REPOSITORY), Decision::Invalid);
}

#[test]
fn invalid_json_and_duplicate_fields_cannot_be_reinterpreted() {
    let text = std::str::from_utf8(REPOSITORY).unwrap();
    for input in [
        vec![],
        vec![0xff],
        b"null".to_vec(),
        format!("{text} {{}}").into_bytes(),
        text.replace("\"revision\": 7", "\"revision\": 4, \"revision\": 7")
            .into_bytes(),
        text.replace("\"alias\":", r#""\u0061lias":"other","alias":"#)
            .into_bytes(),
    ] {
        assert_eq!(preview(POLICY, &input), Decision::Invalid);
    }
    let duplicate = std::str::from_utf8(POLICY).unwrap().replace(
        "\"decision\": \"review\"",
        "\"decision\": \"match\", \"decision\": \"review\"",
    );
    assert_eq!(preview(duplicate.as_bytes(), REPOSITORY), Decision::Invalid);
}

#[test]
fn rejects_positional_arrays_even_when_the_values_would_match() {
    let request = repository();
    for array in [
        encoded(json!([
            request["operation"],
            request["source"],
            request["target"]
        ])),
        changed(
            REPOSITORY,
            "/source",
            json!(["orchard", "orders", "deploy", 7]),
        ),
        changed(
            REPOSITORY,
            "/target",
            json!([
                42001,
                "orchard-demo/orders",
                "repository",
                null,
                "DEPLOY_TOKEN"
            ]),
        ),
    ] {
        assert_eq!(preview(POLICY, &array), Decision::Invalid);
    }

    let document = policy();
    let rule = &document["rules"][0];
    for array in [
        encoded(json!([document["context"], document["rules"]])),
        changed(
            POLICY,
            "/context",
            json!(["orchard", "orders", "build-helper"]),
        ),
        changed(
            POLICY,
            "/rules/0",
            json!(["build-helper", "match", rule["delivery"]]),
        ),
        changed(
            POLICY,
            "/rules/0/delivery",
            json!([request["operation"], request["source"], request["target"]]),
        ),
    ] {
        assert_eq!(preview(&array, REPOSITORY), Decision::Invalid);
    }
}

#[test]
fn validates_the_entire_policy_before_returning_a_match() {
    for (field, value) in [
        ("/rules/1/decision", json!("allow")),
        ("/rules/1/principal", json!("*")),
        (
            "/rules/1/delivery/operation",
            json!("github.actions.delete_secret"),
        ),
        ("/rules/1/delivery/target/repository_id", json!(0)),
        ("/rules/1/delivery/source/tenant", json!("vineyard")),
        ("/rules/1/delivery/source/project", json!("other")),
        ("/context/principal", json!("*")),
        ("/context/tenant", json!("")),
    ] {
        assert_eq!(
            preview(&changed(POLICY, field, value), REPOSITORY),
            Decision::Invalid,
            "{field}"
        );
    }
}

#[test]
fn duplicate_and_conflicting_rules_fail_in_either_order() {
    let rule = policy()["rules"][0].clone();
    let mut other = rule.clone();
    other["decision"] = json!("review");
    for rules in [
        json!([rule, rule]),
        json!([other, rule]),
        json!([rule, other]),
    ] {
        let duplicate = changed(POLICY, "/rules", rules);
        assert_eq!(preview(&duplicate, REPOSITORY), Decision::Invalid);
    }
    other["principal"] = json!("second-helper");
    let separate = changed(POLICY, "/rules", json!([other, rule]));
    assert_eq!(preview(&separate, REPOSITORY), Decision::Match);
}

#[test]
fn scope_must_agree_with_environment_presence() {
    let mut without = repository();
    without["target"]["scope"] = json!("environment");
    assert_eq!(preview(POLICY, &encoded(without)), Decision::Invalid);
    for extra in [Value::Null, json!("staging")] {
        let mut request = repository();
        request["target"]["environment"] = extra;
        assert_eq!(preview(POLICY, &encoded(request)), Decision::Invalid);
    }
    for name in [Value::Null, json!(""), json!("../prod"), json!("Staging")] {
        let request = changed(ENVIRONMENT, "/target/environment", name);
        assert_eq!(preview(POLICY, &request), Decision::Invalid);
    }
}

#[test]
fn reject_unbounded_and_ambiguous_identifiers() {
    for (field, value) in [
        ("/operation", json!("github.actions.get_secret")),
        ("/source/tenant", json!("Orchard")),
        ("/source/project", json!("orders ")),
        ("/source/alias", json!("a".repeat(64))),
        ("/source/alias", json!("deploy\n")),
        ("/source/alias", json!("a--b")),
        ("/source/alias", json!("*")),
        ("/source/alias", json!("déploy")),
        ("/source/revision", json!(0)),
        ("/source/revision", json!(-1)),
        ("/source/revision", json!(7.0)),
        ("/target/scope", json!("organization")),
        ("/target/repository_id", json!(0)),
        ("/target/repository_id", json!("42001")),
        ("/target/repository", json!("orchard-demo")),
        (
            "/target/repository",
            json!("https://example.invalid/orders"),
        ),
        ("/target/repository", json!("a/b/c")),
        ("/target/repository", json!("a/..")),
        ("/target/repository", json!("a/orders%2Fother")),
        ("/target/repository", json!("Team/Orders")),
        (
            "/target/repository",
            json!(format!("{}/repo", "a".repeat(40))),
        ),
        (
            "/target/repository",
            json!(format!("org/{}", "r".repeat(101))),
        ),
        ("/target/name", json!("GITHUB_TOKEN")),
        ("/target/name", json!("9TOKEN")),
        ("/target/name", json!("lower_case")),
        ("/target/name", json!("A".repeat(65))),
    ] {
        let request = changed(REPOSITORY, field, value);
        assert_eq!(preview(POLICY, &request), Decision::Invalid, "{field}");
    }
}

#[test]
fn inclusive_input_limits_count_all_bytes_including_whitespace() {
    let mut p = POLICY.to_vec();
    let mut r = REPOSITORY.to_vec();
    p.resize(65_536, b' ');
    r.resize(4096, b' ');
    assert_eq!(preview(&p, &r), Decision::Match);
    p.push(b' ');
    r.push(b' ');
    assert_eq!(preview(&p, REPOSITORY), Decision::Invalid);
    assert_eq!(preview(POLICY, &r), Decision::Invalid);
}

#[test]
fn cap_rule_count_independently_of_document_size() {
    let mut doc = policy();
    let mut rules = Vec::new();
    for id in 1..=129 {
        let mut entry = doc["rules"][0].clone();
        entry["delivery"]["target"]["repository_id"] = json!(id);
        rules.push(entry);
    }
    doc["rules"] = Value::Array(rules);
    let too_many = encoded(doc.clone());
    assert!(too_many.len() < 65_536);
    assert_eq!(preview(&too_many, REPOSITORY), Decision::Invalid);
    doc["rules"].as_array_mut().unwrap().pop();
    assert_eq!(preview(&encoded(doc), REPOSITORY), Decision::Deny);
}

#[test]
fn principal_selects_the_effect_regardless_of_rule_order() {
    let one = policy()["rules"][0].clone();
    let mut two = one.clone();
    two["principal"] = json!("second-helper");
    two["decision"] = json!("review");

    for rules in [json!([one, two]), json!([two, one])] {
        let first = changed(POLICY, "/rules", rules);
        let second = changed(&first, "/context/principal", json!("second-helper"));
        assert_eq!(preview(&first, REPOSITORY), Decision::Match);
        assert_eq!(preview(&second, REPOSITORY), Decision::Review);
    }
}
