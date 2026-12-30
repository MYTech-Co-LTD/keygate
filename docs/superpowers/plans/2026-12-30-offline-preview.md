# Offline GitHub delivery preview implementation plan

**Goal** — Let an operator test an exact delivery rule against synthetic data on a computer without credentials.

**Architecture** — Keep input parsing, validation and decision logic in a Rust library. A short CLI handles the operator-selected fixture, stdin, static help and a fixed result. Work through the following tasks in order because they share one wire contract.

**Stack** — One Cargo package, Rust 2024, Serde and serde_json. Commit the dependency lockfile. Use the standard test harness.

**Design** — [KeyGate design and trust boundaries](../specs/2026-12-30-keygate-design.md)

## Global constraints

- The command is `keygate preview --policy FILE < REQUEST.json`. Accept one UTF-8 JSON object per input.
- Cap the policy at 65,536 bytes and 128 rules. Cap the request at 4,096 bytes. Include whitespace in the limits.
- Bind an exact source revision and destination to an operator-provided simulated principal. Never infer authority from a CLI result.
- Keep the simulation offline. No credential stores, ambient service credentials, telemetry, subprocesses or provider writes in the application.
- Expose four fixed JSON results on stdout. Leave stderr empty. Never reflect caller inputs or filesystem paths.

## Wave 1 · Policy contract

Files in this change are `Cargo.toml`, `Cargo.lock`, `src/lib.rs`, `src/model.rs`, library tests and `examples/*.json`.

- [x] Create a policy with one allowed repository destination and one environment destination requiring review. Use the same source and destination name to make the scope distinction observable.
- [x] Start with a failing test for the public function `preview(policy: &[u8], request: &[u8]) -> Decision`. This assertion must fail when all input is rejected.

```rust
assert_eq!(preview(POLICY, REPOSITORY), Decision::Match);
assert_eq!(preview(POLICY, ENVIRONMENT), Decision::Review);
```

- [x] Run `cargo test --locked --lib`. Implement typed, strict objects for the context, rule, delivery, source and target. Validate the whole policy before matching any rule.
- [x] Vary one field at a time. A different principal, tenant, project, source alias, revision, repository ID, repository name, environment or destination name must yield `Decision::Deny`.
- [x] Add rejection cases for malformed UTF-8, trailing values, duplicate and unknown fields, positional arrays, zero IDs, ambiguous rules, inconsistent scope and exceeded limits. Assert `Decision::Invalid`. Re-run all library tests.
- [x] Commit the model and tests together after formatting and linting.

## Wave 2 · Command boundary

Files in this change are `src/main.rs`, `tests/preview.rs` and the examples used as process inputs.

- [x] Run a real binary from an integration test. The process must fail this check before output and exit status handling exist.

```rust
assert_eq!(output.status.code(), Some(2));
assert_eq!(output.stdout, b"{\"mode\":\"preview\",\"decision\":\"review\"}\n");
assert!(output.stderr.is_empty());
```

- [x] Parse the exact CLI form. Bound each read with a limit plus one sentinel byte. Handle read and write failures without a panic.
- [x] Test all four results, explicit help, unexpected arguments, missing files, oversized streams and a synthetic marker in malformed data. Assert exact bytes on both streams and never rely on substring redaction.
- [x] Run `cargo test --locked --test preview` and commit the command with its process tests.

## Wave 3 · Reproduction and review

- [x] Write a bilingual quick start, field and exit code reference, contributor guidance and a safe private reporting path. Include a working denied case.
- [x] Verify format, Clippy, unit tests and process tests against the locked dependencies. Repeat on a clean export offline. Compare the local and published Git trees.
- [x] Request an independent review. Require a reviewed pull request and track isolated remote CI separately from the local evidence. Leave deployment disabled.
