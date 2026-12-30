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

## Roadmap

1. **Current** — Offline policy preview for GitHub Actions repository and environment secrets.
2. **Next** — Isolate a local executor from agent-controlled code and establish device enrollment, recovery and approval boundaries.
3. **Later** — Test delivery to a disposable GitHub destination, then consider narrow MCP tools, site-specific browser adapters and customer-controlled team executors.

See the [first milestone](https://github.com/MYTech-Co-LTD/keygate/milestone/1) and [design](docs/superpowers/specs/2026-12-30-keygate-design.md) for the evidence required at each step.

[Contributions](CONTRIBUTING.md) are welcome. Please [report security concerns privately](https://github.com/MYTech-Co-LTD/keygate/security/advisories/new).

Licensed under [Apache-2.0](LICENSE).
