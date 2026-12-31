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
| One-time approval | `cargo test --locked --lib approval::tests::` | Independent review, expiry, revocation, races, uncertain outcomes and reconciliation |
| Simulated recovery | `cargo test --locked --lib approval::recovery::` | Consumption, revocation, restart, interrupted confirmations, rollback, independent review, upgrades, reinstall, invalidation, verified restore, step order and tenant isolation |
| Arguments, pipes or output | `cargo test --locked --test preview` | Real child process, fixed output, silent broken pipes, rejected policy symlinks and documented exits |
| Examples | Both test layers | The same JSON fixtures are compiled into the tests and available to the CLI |

## One-time approval

The [test-only model](../src/approval/mod.rs) uses the [environment request](../examples/environment.json) and [policy](../examples/policy.json). Start with the [scenarios](../src/approval/tests.rs). The first command runs the single-session cases. The second isolates the threaded cases in release mode.

```sh
cargo test --locked --lib approval::tests::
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

## First seven M4 scenarios

The [test driver](../src/approval/recovery/tests.rs) runs the seven cases below, two [interrupted confirmation cases](#interrupted-confirmations), two [rollback cases](#missing-and-rolled-back-records), two [reconciliation cases](#independent-reconciliation) , two [lifecycle cases](#upgrades-uninstall-and-reinstall) and two [handoff cases](#invalidation-and-verified-restore) and two [tenant cases](#renamed-requests-and-another-tenant) from the [personal Mac executor specification](superpowers/specs/2026-12-30-personal-mac-executor.zh-CN.md). Both commands run twenty cases on Ubuntu and macOS. [T01](#sample-replay-and-step-order) runs with the CLI process tests. The regular library test jobs include them.

```sh
cargo test --locked --lib approval::recovery::
cargo test --release --locked --lib approval::recovery::
```

The [writer](../src/approval/recovery.rs) models one active destination at a time. A simulated restart discards the approval session, any loaded sample and any unsaved reply. The driver retains a simulated committed record and a separate register. It compares immutable records by value. The driver also keeps the receiver's stored packet and the event log out of the writer's view.

Use the [staging request](../examples/environment.json) and [repository request](../examples/repository.json) as separate inputs. The [preview policy](../examples/policy.json) returns `match` for the repository request. Keep that behavior unchanged. In the model, give each positive case its own exact `review` rule and a fresh independent approval. Never convert a preview result into a grant.

T08 takes a display snapshot from the trusted rule independently of the proposal. The driver checks the approval, confirmed record and received packet against that snapshot. A different scope or source revision must prevent approval. The snapshot models the displayed delivery fields only. There is no operator UI.

For each run, start from a known state and fix the event order in advance. Count source reads, handoffs to the receiver and receiver writes separately. Keep these observations and the interruption point hidden from the service. After a simulated restart, let it consult only its own records and the independent confirmation of their freshness.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T08 | Approve each scope in a separate run. | Consumption commits, independent confirmation completes, then one read, one handoff and one write occur in order. The revision and destination match the display. |
| T14 | Revoke before consumption. Repeat with revocation after consumption while confirmation is pending. | In the first run the approval is revoked before use. In the second it remains spent. Both runs produce zero reads and zero handoffs. |
| T22 | Stop before consumption commits. On restart, trustworthy state confirms no commit. | No read or handoff occurred. Discard the prior approval and require a new review. |
| T23 | Stop after confirmed consumption but before handoff. | The driver observes zero handoffs. The service sees an unknown outcome and keeps the reservation. |
| T24 | Stop after the receiver writes but before its reply arrives. | The driver observes one write. The service sees the same unknown outcome as T23 and keeps the reservation. |
| T25 | Receive a definitive reply, then stop before saving the result. | The reply is lost with process memory. The outcome stays unknown and the reservation remains. |
| T26 | Save and independently confirm the outcome, then restart. Try both a write and a confirmed non-write. | Return the saved status in each run. The original approval cannot start another handoff. |

T23–T25 repeat the restart and check that no new approval, read or handoff occurs. The controls in T23 and T26 check that a pending confirmation or an outdated record stops the writer.

## Interrupted confirmations

```sh
cargo test --locked --lib approval::recovery::tests::t27
cargo test --locked --lib approval::recovery::tests::t28
```

In these fixtures both the environment and repository rules require review. A fresh writer can approve the repository request. Interrupt a change for the environment and try both targets again. Preview still returns `review` for each, but the writer must refuse both. Check its status, the independent register, the local record and the receiver's observations before and after restart.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T27 | Stop during registration. Separately, mark the change in progress and interrupt the atomic local replacement with either the old or new image remaining. Leave confirmation unfinished. | An early receipt cannot commit the change. The writer stops with zero reads, handoffs and receiver writes in every run. |
| T28 | Save each possible outcome. Interrupt confirmation, submit a new proposal and restart. Deliver the earlier receipt, a stale commit number with matching contents and the current number with either a missing or an opposite outcome. | No definitive result is visible and neither target opens. The pending entry, saved result and receiver's stored packet stay unchanged. |

The first consumption uses destination sequence 1 and commit 1. Saving its result keeps sequence 1 and uses commit 2. T26 supplies the positive control for both confirmed outcomes. In T23 a delayed receipt can finish a pending entry, but the writer still lacks independent evidence after a second restart.

## Missing and rolled back records

```sh
cargo test --locked --lib approval::recovery::tests::t29
cargo test --locked --lib approval::recovery::tests::t30
```

The driver starts with a verified installation and records an independent observation when it witnesses a live confirmation. Recovery can use that observation only if the driver supplies it separately. The writer compares immutable snapshots by value. Installation identity, commit number, policy bytes, policy generation, attempts and outcomes must agree.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T29 | Remove the store, make it unreadable or restore an earlier image. Vary the result for the same attempt. Change policy without an attempt, then restore older policy bytes or an older generation. | Across two restarts the writer preserves the input, creates no store and blocks both scopes. The current verified image still works. |
| T30 | Start both histories with a confirmed non-write. In one, send again with a fresh approval, observe a write and roll both copies back. Withhold independent evidence from both histories. | The two visible pairs are equal. Only the driver observes the extra handoff and write. Both writers stop. No further read, handoff or write occurs. |

T30 also checks a current positive observation, evidence of a newer commit and conflicting evidence with the same commit number. The model cannot determine from the two copies alone which history occurred. It tests the decision to stop when evidence is absent or inconsistent. A source of independent evidence for real installations remains an open design question.

## Independent reconciliation

```sh
cargo test --locked --lib approval::recovery::tests::reconciliation::
```

The [test driver](../src/approval/recovery/tests/reconciliation.rs) keeps the receiver's observation separate from its live reply. It also tracks outstanding handoffs by destination. The writer receives only the submitted evidence and the current reviewer's simulated authority. A restart clears that authority. The original caller and approver cannot act as the independent reviewer.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T31 | Restart after handoff. Withhold proof that writes have ended, then finish the write and deliver the late reply. Vary authority, metadata and the attempt identified by each piece of evidence. Repeat for both definitive outcomes. | The reservation holds until the exact finding is saved and independently confirmed. The next restart preserves the result. No extra read or handoff occurs. The old approval stays spent. |
| T32 | Keep the staging outcome unknown and start a repository write. In a second run, resolve staging and start a new staging write. While each write is in flight, deliver the old reply and finding twice. Submit a third eligible proposal in the second run. | The active attempt, both records and their reservations stay unchanged. The third proposal is refused without queuing. Only the current reply completes the active attempt. Both runs have two reads, two handoffs and one receiver write. |

In T32, the first handoff produces a confirmed non-write at the receiver, but its reply never reaches the original session. The next handoff uses sequence 1 at the other scope or sequence 2 at the same scope. After a repository write completes, the driver can still resolve the earlier staging reservation without changing the repository result.

## Upgrades, uninstall and reinstall

```sh
cargo test --locked --lib approval::recovery::tests::lifecycle::
```

The [test driver](../src/approval/recovery/tests/lifecycle.rs) starts, stops and replaces instances of one installation. Each instance receives two observations from the driver when it starts: the registration of its build is in force, and no earlier instance can still send. An instance that starts without either never runs. A record also carries a format. Only an upgraded build migrates it, one format at a time, through the same register as any other change.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T33 | Stop one instance that holds material, then start another without proof that the first can no longer send. Stop another while it has a marked consumption or migration and its registration is lost. Separately fail re-registration and interrupt a migration before it is marked, before it lands and before it is confirmed. Deliver a late receipt. | Each instance refuses both scopes across two restarts and cannot land a marked change. A stopped instance never resumes, whatever the driver establishes later. Once the driver verifies the registration, the end of the earlier instance and the latest record, the unknown destinations stay reserved and another destination needs a fresh approval. Rolling both records back keeps the writer stopped. |
| T34 | Stop the instance after a receiver write whose reply is lost, then withdraw its registration. Repeat with an instance that has not stopped and still holds the sample it read, or waits for a reply. Reinstall as a new installation, then with the preserved history. | No instance can read, hand off, accept a reply or resume. The pending record, its register entry and the evidence stay equal throughout. The new installation is refused with and without the earlier evidence. The preserved history leaves the destination unknown and reserved, with no further read or handoff. |

In T33 the migration changes only the format and the commit number. A late receipt completes the register but supplies no evidence. Only then does the driver provide the observation of the landed record. The old build cannot operate the migrated record, and a build may not skip a format. Both reserved destinations survive one migration. No step in these cases asks for the status of a stopped instance before it tries to write. T34 ends with a control. After the same uninstall and a verified reinstall, an installation without an unknown attempt is available again. Its earlier grant stays unusable.

## Invalidation and verified restore

```sh
cargo test --locked --lib approval::recovery::tests::handoff::
```

The [test driver](../src/approval/recovery/tests/handoff.rs) uses the model of the earlier cases without adding to it. It counts each read, handoff and receiver write separately and keeps every earlier permit.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T15 | Read the material. Revoke the approval, or stop the instance when its registration is lost. Separately hand off and lose contact, with and without a receiver write. | Nothing is handed off after the invalidation. After the lost contact exactly one handoff occurred. The destination stays reserved across two restarts, and nothing is read or handed off again. |
| T37 | Confirm a non-write at one destination and leave another without a result. Approve a permit, then interrupt the instance again. Restore without evidence, with evidence of an older record, without the registration or without the end of the earlier instance. Repeat with all three verified and approve again. | Each missing part stops both destinations. With all three, the destination without a result stays reserved and no earlier permit starts a handoff at the other. The new approval causes one read, one handoff and one receiver write. The reserved destination is unchanged afterwards. |

In T37 the earlier permits are the two already consumed and the one approved just before the last interruption. Each is tried while a new approval is pending, so a permit cannot spend that approval in its place. In each stopped state a proposal, a read and a handoff are tried at both destinations. After the new write, the two earlier records are compared with the records from before it. T35 remains open. The model has no output, log, audit or crash-report surface that could carry a marker.

## Sample replay and step order

```sh
cargo test --locked --test preview t01
cargo test --locked --lib approval::recovery::tests::steps::
```

T01 lives with the [CLI process tests](../tests/preview.rs). It starts the real program for each of the four sample classes and compares both output streams byte for byte. T16 uses the [test driver](../src/approval/recovery/tests/steps.rs) and the model of the earlier cases without adding to it.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T01 | Run the repository, environment and denied samples, then an empty object. | One fixed JSON line with the preview marker, an empty error stream, no input echoed, and exit codes 0, 2, 3 and 4 in that order. |
| T16 | Approve and register a consumption. At every later stage of the write, try each step that could advance it: land, confirm a receipt, read, hand off, accept a reply and save. After each consumption is marked but not landed, offer a reply that names the pending attempt. Before each handoff, offer a reply that names the current attempt. Then start a second write at the same destination. While its consumption and its result await confirmation, offer a reply made for the pending version and the receipt from before, as well as the earlier ones. | No step advances early, again or late. No record, observation, held step or driver note changes. Each write hands off exactly once and saves the result of its own reply. The case tries 77 refused steps and asserts the count. |

The program contains no networking code and depends only on the JSON parser. The network-restricted job described under [Test the network restriction on macOS](#test-the-network-restriction-on-macos) runs T01 with networking denied and confirms the restriction first. That job cannot show that no connection was attempted, and it takes no count of sends. The command-line tests must also refuse four deliberate changes to the program: a request printed to the error stream, a wrong exit code, a dropped preview marker and a second line. Two more changes to the model cover the reply before the handoff and a receipt accepted without regard to its content.

## Renamed requests and another tenant

```sh
cargo test --locked --lib approval::recovery::tests::tenants::
```

The [tenant test driver](../src/approval/recovery/tests/tenants.rs) seeds one service record with a policy for each tenant and project, then runs the writer for one of them. A view returns only attempts of the writer's tenant and project. A location is still occupied once across all tenants, and an unresolved reservation held by another tenant or project blocks a new proposal there with the same refusal as any other ineligible request. Only a policy naming the same tenant and project may replace its entry, and only while that scope holds no unresolved attempt. Replacing a policy touches only the calling tenant and project.

| Case | Event sequence | Required observation |
| --- | --- | --- |
| T18 | Leave one staging attempt unknown. Under the same tenant propose the same location again with another alias, revision, receiving account and repository name. Then switch the writer to another project of the same tenant and to another tenant. | Every renamed request is refused before approval. The other project and tenant see no record of it. No attempt, event or proof changes. The original tenant still sees the destination reserved and the old permit stays spent. |
| T19 | Leave one environment-scope attempt unknown. The other tenant queries and contends for that location, then tries to replace a foreign policy and to replace its own. The original tenant requests the repository-scope secret of the same name. | The other tenant sees no record, gets the same refusal and changes nothing. Its foreign replacement is refused; its own succeeds while the first tenant remains unresolved, changing only its own policy entry. The original tenant cannot resend at the environment scope. The repository-scope item is a different location: one new approval, one handoff and one receiver write, while the environment scope remains reserved. At the end the original tenant's own unresolved attempt blocks its own policy replacement. |

The tests seed the record with policies for the tenants and projects they use. A request identifier is assigned by the service on admission; each fresh proposal above is a new request.

All twenty in-memory cases assume one active operation. The driver supplies synthetic authority, evidence and observations of registration and retirement. No OS service, installer, persistent storage, real reviewer or provider participates. The other 17 criteria remain open.

## GitHub Actions

[The test workflow](../.github/workflows/test-gate.yml) checks the proposed merge with `main`. It runs formatting, Clippy, workflow consistency, unit tests and CLI process tests on GitHub-hosted Ubuntu. The `test-offline` job repeats the tests in release mode on a GitHub-hosted macOS runner using the network restriction above. It then runs both modes of the isolation experiment. The manual trigger runs against the selected ref once the workflow is on the default branch.

Edit [the manifest](../testgate.manifest.yaml) to change the checks. Use Python 3 with PyYAML 6 to regenerate the workflow. The second command is read-only and fails when the committed file differs.

```sh
python3 scripts/render_test_gate.py
python3 scripts/render_test_gate.py --check
```

Each job gets a fresh runner. The Rust jobs have read-only repository access, discard checkout credentials and use no shared writable cache, deployment environment or project secret.

[The contribution check](../.github/workflows/discipline.yml) reads PR metadata and issue state with a short-lived, read-only GitHub token. It never checks out the proposed code. For a feature or fix, reference an open issue in the same repository with a line such as `Closes #123`. External contributors need a maintainer to approve their workflow run. Inspect workflow edits and build scripts before granting approval. A passing check does not replace a maintainer's review.
