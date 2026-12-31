# KeyGate

[中文](README.zh-CN.md) · [Preview format](docs/preview.md) · [Design](docs/superpowers/specs/2026-12-30-keygate-design.md) · [Security](SECURITY.md)

KeyGate lets you check an agent's proposed GitHub Actions secret delivery **before a credential is involved**. A local policy compares the caller, source revision and exact destination.

> [!IMPORTANT]
> The current CLI is an offline simulator. Use synthetic data only. It has no vault, live authentication, GitHub write access or browser control. A match cannot authorize another program to act.

## Try it

Use a current stable Rust toolchain with Cargo. The first build may download the dependencies pinned in [Cargo.lock](Cargo.lock). The built program runs offline without a GitHub login.

```sh
cargo build --locked
./target/debug/keygate preview --policy examples/policy.json < examples/repository.json
```

```json
{"mode":"preview","decision":"match"}
```

The [example policy](examples/policy.json) gives a simulated caller two different rules for the same source revision and secret name. Change only the destination to see how scope affects the decision.

| Request | Destination | Decision | Exit |
| --- | --- | --- | --- |
| [repository.json](examples/repository.json) | Repository secret | `match` | 0 |
| [environment.json](examples/environment.json) | `staging` environment | `review` | 2 |
| [denied.json](examples/denied.json) | `production` environment | `deny` | 3 |
| An empty object (`{}`) | Incomplete request | `invalid` | 4 |

```sh
./target/debug/keygate preview --policy examples/policy.json < examples/environment.json
```

This example intentionally exits with status 2. The program emits one fixed JSON line. It never includes a request field, a file path or a parser diagnostic in the response.

## Why start here?

A repository secret and an environment secret can have the same name and different readers. An assistant that can identify a credential should still need a rule for the destination. The examples let reviewers evaluate those rules without trusting a model with a token.

A local file can simulate a principal. Anyone who can edit that file can change the simulation. **Do not wire this CLI into a privileged workflow as an authorization check.**

## Exercise the approval rules

The environment example above returns `review`. To explore what an independent approval would mean, run the synthetic scenarios in the Rust test harness.

```sh
cargo test --locked --lib approval::tests::
```

One test races 16 threads for the same approval. Another simulates a lost response and blocks a retry until the original attempt is reconciled. These [tests](docs/testing-handbook.md#one-time-approval) model one session in memory. Restarting the process discards its state. The CLI has no approval command and cannot grant permission to execute.

## Simulate an interrupted delivery

```sh
cargo test --locked --lib approval::recovery::
```

The [first seven scenarios](docs/testing-handbook.md#first-seven-m4-scenarios) include a receiver that writes once and loses its reply. After a simulated restart the writer sees the same record as if it had stopped before sending. It holds the destination and refuses to retry.

Two [interrupted confirmation tests](docs/testing-handbook.md#interrupted-confirmations) check a wider stop. If the writer cannot verify that its record is current, it refuses new work even for a different destination. A late confirmation for a prior commit cannot release a saved result.

The [two rollback tests](docs/testing-handbook.md#missing-and-rolled-back-records) show why matching backups are insufficient. If both copies came from before a write, they can agree and still omit it. Without independent evidence of freshness, the writer stops.

The [two reconciliation tests](docs/testing-handbook.md#independent-reconciliation) ask what would let a reviewer release a destination. A name, a timestamp or a fresh approval is insufficient. The reviewer needs current authority, evidence of the exact outcome and confirmation that outstanding writes have ended. A late reply cannot settle a newer attempt.

The [two lifecycle tests](docs/testing-handbook.md#upgrades-uninstall-and-reinstall) ask what an upgrade or a reinstall must prove. A new instance does not run until the driver confirms its registration, that earlier instances can no longer send and that its record is current. A stopped instance never resumes, so a later registration cannot revive its material. An interrupted migration or a reinstall without the earlier history keeps the writer stopped, and an unresolved destination stays reserved.

The [two handoff tests](docs/testing-handbook.md#invalidation-and-verified-restore) ask what may be sent after something goes wrong. An invalidation seen after the material is read prevents the handoff. A lost contact keeps the destination reserved. After a verified restore, earlier permits send nothing and a new approval sends once.

The [sample replay and step order tests](docs/testing-handbook.md#sample-replay-and-step-order) give the command line its acceptance record and ask whether a confirmation can advance the wrong step. The four offline samples return one fixed line each. An early, repeated or late step never advances a write.

The [two tenant tests](docs/testing-handbook.md#renamed-requests-and-another-tenant) add another tenant to the same record. An instance sees only the records of its own tenant and project. Another tenant's unresolved reservation blocks a proposal at that location with the same refusal as any other ineligible request. Renaming the request or changing project or tenant never clears a reservation.

Twenty scenarios run in memory and one replays the command line. Real storage, reboot behavior, reviewer identity, registration and sources of evidence remain unverified.

## Run the macOS isolation experiment

On a trusted checkout, use an ordinary macOS account with Rust, rustfmt and Python 3 installed.

```sh
/usr/bin/python3 -I tests/macos/run.py
```

Two restricted test processes exchange a proposal and a single reply. Only the executor can copy a fresh synthetic marker to a fixed private file. The driver checks the bytes, tests rejection and removes the temporary directory. The [test handbook](docs/testing-handbook.md#macos-process-isolation) describes the separate-user check in CI and the limits of this experiment. No real credentials are needed.

## Roadmap

1. **Current** — Offline policy preview, test-only approval and recovery models, and a synthetic macOS isolation experiment.
2. **Next** — Evaluate the remaining 17 [personal Mac executor criteria](docs/superpowers/specs/2026-12-30-personal-mac-executor.zh-CN.md), including operator identity, isolation across tenants and recovery during upgrades.
3. **Later** — Test delivery to a disposable GitHub destination, then consider narrow MCP tools, site-specific browser adapters and customer-controlled team executors.

See the [project milestones](https://github.com/MYTech-Co-LTD/keygate/milestones) and [design](docs/superpowers/specs/2026-12-30-keygate-design.md) for the evidence required at each step.

[Contributions](CONTRIBUTING.md) are welcome. Please [report security concerns privately](https://github.com/MYTech-Co-LTD/keygate/security/advisories/new).

Licensed under [Apache-2.0](LICENSE).
