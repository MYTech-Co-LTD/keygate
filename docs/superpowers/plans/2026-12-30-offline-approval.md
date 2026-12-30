# Offline approval implementation plan

Follow [the M2 design](../specs/2026-12-30-keygate-design.md#m2--offline-one-time-approval) and [issue #4](https://github.com/MYTech-Co-LTD/keygate/issues/4). The deliverable is an executable specification using synthetic fixtures. Use the existing Rust package and its library test job. Keep the CLI, input and output formats, production library API, dependencies and storage unchanged.

The steps share the same state transitions and test module. Complete them in order. For each change, run the focused test before and after implementing the transition. End each wave with the full [test suite](../../testing-handbook.md), including the offline release build.

## Wave 1 · Specify the session

1. Record the approval lifecycle, boundaries and failure cases in the design before changing Rust.
2. Establish the existing CLI and library test results. Keep the preview fixtures unchanged.

## Wave 2 · Exercise the transitions

1. Start in a test-only module under `src/approval`. Check operator identity, eligibility and exact delivery binding. Include two individually eligible targets and a semantically identical request formatted differently.
2. Check the exclusive deadline, monotonic clock, overflow, revocation, policy replacement and stale handles. Test cross-session and cross-principal attempts.
3. Record applied, not applied and unknown results. Reject out-of-order reports, retries, stale reconciliation and attempts to reset uncertainty by replacing policy.
4. Race multiple consumers and race consumption against revocation with thread barriers. Require a single winner. Use no sleeps or live services.

Run `cargo test --locked --lib approval::` for these scenarios. The existing `cargo test --locked --lib` must discover them automatically.

## Wave 3 · Verify the boundaries

1. Document reproduction in the testing handbook and link it from both quick starts.
2. Run the existing CLI process tests and check the compiled CLI against all four examples. Verify that a normal build excludes the model.
3. Independently review the transitions, then verify the published tree and the proposed merge through GitHub Actions. Leave approval and merging to maintainers.
