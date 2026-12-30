# Testing KeyGate

Use a current stable Rust toolchain with Cargo, rustfmt and Clippy. These checks run from the repository root on Ubuntu and macOS.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --lib
cargo test --locked --test preview
```

| Change | First test to run | Evidence |
| --- | --- | --- |
| JSON input or limits | `cargo test --locked --lib` | Exact boundaries, object shapes, unknown fields and duplicate keys |
| Authorization simulation | `cargo test --locked --lib` | Single-field changes, principal isolation, no inherited scopes, order independence |
| One-time approval | `cargo test --locked --lib approval::` | Independent review, expiry, revocation, races, uncertain outcomes and reconciliation |
| Arguments, pipes or output | `cargo test --locked --test preview` | Real child process, fixed output, silent broken pipes, rejected policy symlinks and documented exits |
| Examples | Both test layers | The same JSON fixtures are compiled into the tests and available to the CLI |

## One-time approval

The [test-only model](../src/approval/mod.rs) uses the [environment request](../examples/environment.json) and [policy](../examples/policy.json). Start with the [scenarios](../src/approval/tests.rs). The first command runs all approval cases. The second isolates the threaded cases in release mode.

```sh
cargo test --locked --lib approval::
cargo test --release --locked --lib approval::tests::concurrent_
```

| Scenario | What to check |
| --- | --- |
| Another request also qualifies for review | The original approval still applies only to the first delivery. A formatting change preserves it. |
| Operator revokes, replaces the policy or advances the clock to the deadline | The old approval cannot be used. Restoring the old policy cannot revive it. |
| Multiple threads try to consume the same approval | Exactly one attempt starts. A simultaneous revocation and start cannot both succeed. |
| Response is lost | Keep the session blocked until the designated reviewer reconciles the original attempt. A fresh approval is required even if the reviewer confirms no write occurred. |

The harness chooses the identities, time and simulated results. The [design](superpowers/specs/2026-12-30-keygate-design.md#m2--offline-one-time-approval) defines what a single session can demonstrate. No test exercises live authentication, crash recovery or coordination across sessions. The CLI never receives approval handles.

## Reproduce offline

On a machine with the toolchain installed, first fetch pinned crates with `cargo fetch --locked`. Once the dependencies are present, disconnect from the network or use a network-denied sandbox. Cargo's `--offline` flag constrains Cargo itself. Use operating-system controls to test the whole process.

```sh
cargo test --locked --offline
cargo build --release --locked --offline
./target/release/keygate preview --policy examples/policy.json < examples/repository.json
```

Check that the last command returns a single `match` line and status 0. Try `environment.json` and `denied.json` in turn. Expect `review` with status 2 and `deny` with status 3. Empty input is `invalid` with status 4.

### Test the network restriction on macOS

On macOS with rustup, Python 3 and `/usr/bin/sandbox-exec`, run the following from a trusted checkout.

```sh
bash scripts/test-offline-macos.sh
```

This checks the **committed** version at `HEAD`. It exports the build inputs into a fresh directory and stages the locked crates with `cargo vendor`. That preparation may access the network. The release build and both test suites then run with a temporary home, a clean environment, Cargo's frozen mode and an OS rule denying network access. The check requires a loopback socket bind to fail with a permission error before starting the build. Missing sandbox support fails the job.

The check establishes that the tested inputs work without network access. It cannot prove that code never attempted a connection. The sandbox profile only restricts networking. Run untrusted contributions on disposable runners, away from private files.

## Scope of the preview and approval checks

The simulator cannot establish caller identity, enforce an OS boundary or verify a live integration. Withhold changes that introduce a network dependency at runtime, expose input in process output or silently allow a broader destination.

## macOS process isolation

Run the [test driver](../tests/macos/run.py) on a trusted checkout as an ordinary macOS user. It requires `rustc`, `rustfmt`, Python 3 and the operating system's `sandbox-exec` tool. It compiles the fixtures directly and uses a new temporary directory. Neither fixture is included in the application.

```sh
/usr/bin/python3 -I tests/macos/test_driver.py
/usr/bin/python3 -I tests/macos/run.py
```

The first command runs [failure tests](../tests/macos/test_driver.py). A missing compiler or fixture, invalid argument, unexpected tool output or timeout must cause a nonzero exit with a fixed diagnostic. The test for local execution checks that switching users is refused outside the hosted job. The second command runs the actual experiment.

The [agent](../tests/macos/agent.rs) and [executor](../tests/macos/executor.rs) share one inherited Unix socket pair. Each program gets a different sandbox profile and must observe a permission error when binding a loopback socket. The agent can read a public proposal. It must fail to read or write the private files. The executor must fail to change its inputs or read the public proposal file. The driver rejects output on either process's stdout or stderr.

The driver independently checks the complete reply bytes and end of stream. Two executors receive the same proposal before the driver reads either reply. Exactly one must create the private result. The driver then exercises both test processes together.

| Condition | Reply | Evidence |
| --- | --- | --- |
| Exact [staging fixture](../examples/environment.json) and independent approval | `simulated` | The private result equals the 32 synthetic bytes generated for the test |
| Wrong or absent approval, different target, extra fields, oversized or repeated request | `blocked` | No new result or overwrite |
| Source fails validation after exclusive creation | `unknown` | Fixing the source and resending cannot overwrite the reservation |

The local run uses the same user for both roles. On a disposable [GitHub-hosted Mac](https://docs.github.com/en/actions/reference/runners/github-hosted-runners#administrative-privileges), the job also requests `--separate-users`. It verifies the agent's selected identity differs from the runner and root, then uses noninteractive `sudo` to run the agent as the existing unprivileged `nobody` user. The executor runs under the original non-root user. Do not run the CI mode on a developer workstation.

The driver, fixture code and compiler are trusted in this experiment. The macOS manual marks `sandbox-exec` deprecated. The test cannot protect against a malicious supervisor or demonstrate secure storage, live authentication, cross-restart replay protection or isolation of an unrestricted agent. The [M3 design](superpowers/specs/2026-12-30-keygate-design.md#m3--macos-isolation-experiment) explains why it uses a single byte-exact request independently of the approval model.

## GitHub Actions

[The test workflow](../.github/workflows/test-gate.yml) checks the proposed merge with `main`. It runs formatting, Clippy, workflow consistency, unit tests and CLI process tests on GitHub-hosted Ubuntu. The `test-offline` job repeats the tests in release mode on a GitHub-hosted macOS runner using the network restriction above. It then runs both modes of the isolation experiment. The manual trigger runs against the selected ref once the workflow is on the default branch.

Edit [the manifest](../testgate.manifest.yaml) to change the checks. Use Python 3 with PyYAML 6 to regenerate the workflow. The second command is read-only and fails when the committed file differs.

```sh
python3 scripts/render_test_gate.py
python3 scripts/render_test_gate.py --check
```

Each job gets a fresh runner. The Rust jobs have read-only repository access, discard checkout credentials and use no shared writable cache, deployment environment or project secret.

[The contribution check](../.github/workflows/discipline.yml) reads PR metadata and issue state with a short-lived, read-only GitHub token. It never checks out the proposed code. For a feature or fix, reference an open issue in the same repository with a line such as `Closes #123`. External contributors need a maintainer to approve their workflow run. Inspect workflow edits and build scripts before granting approval. A passing check does not replace a maintainer's review.
