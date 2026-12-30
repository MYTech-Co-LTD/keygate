# Testing KeyGate

Use a current stable Rust toolchain with Cargo, rustfmt and Clippy. Run these commands from the repository root. All four must pass before review.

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
| Arguments, pipes or output | `cargo test --locked --test preview` | Real child process, fixed output, no diagnostics, documented exits |
| Examples | Both test layers | The same JSON fixtures are compiled into the tests and available to the CLI |

## Reproduce offline

On a machine with the toolchain installed, first fetch pinned crates with `cargo fetch --locked`. Once the dependencies are present, disconnect from the network or use a network-denied sandbox. Cargo's `--offline` flag constrains Cargo itself. Use operating-system controls to test the whole process.

```sh
cargo test --locked --offline
cargo build --release --locked --offline
./target/release/keygate preview --policy examples/policy.json < examples/repository.json
```

Check that the last command returns a single `match` line and status 0. Try `environment.json` and `denied.json` in turn. Expect `review` with status 2 and `deny` with status 3. Empty input is `invalid` with status 4.

## What this verifies

Tests establish the behavior of a simulator. They do not prove the identity of a caller, sandbox another process or test any live integration. Withhold changes that introduce a network dependency at runtime, expose input in process output or silently allow a broader destination.

Public contributions must run without deployment privileges, shared writable state or long-lived credentials. Track remote build isolation in [issue #2](https://github.com/MYTech-Co-LTD/keygate/issues/2).
