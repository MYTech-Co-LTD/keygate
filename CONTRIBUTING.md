# Contributing to KeyGate

Start with the [offline contract](docs/preview.md) and [design](docs/superpowers/specs/2026-12-30-keygate-design.md). The current scope is small enough to run with synthetic fixtures on one machine.

1. Check for an existing issue. Open one before a feature or fix. Send sensitive reports through [private reporting](SECURITY.md).
2. Discuss changes to the trust boundary, wire format or storage model before implementation. Update the design first once agreed.
3. Add a failing test for the behavior, then make the smallest change that satisfies it. Use sample identifiers and no real credentials.
4. Run the [checks](docs/testing-handbook.md) and describe what you verified. Include exact exit codes if CLI results changed.
5. Submit a pull request with a title such as `fix(policy): reject duplicate delivery rules`. For features and fixes, link an open issue using GitHub's closing syntax. A maintainer reviews changes before a squash merge.

Changes should preserve strict parsing, default denial and the fixed output vocabulary. Do not log raw parser failures. Avoid sending data to remote services during tests. Never include private paths, live tokens, browser profiles, credentials or screenshots containing hidden fields in an issue, test, commit or PR.

The repository uses the [Apache License 2.0](LICENSE). Please contribute only material you have the right to submit under that license.
