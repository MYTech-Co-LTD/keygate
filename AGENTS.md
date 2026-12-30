# KeyGate contributor notes

Read the [architecture](docs/superpowers/specs/2026-12-30-keygate-design.md) before changing code. Follow the [preview contract](docs/preview.md), [contribution guide](CONTRIBUTING.md) and [test handbook](docs/testing-handbook.md).

- Keep the offline simulator free of credential handling, account discovery, provider calls and telemetry.
- Work with synthetic fixtures. Do not open private environment files or credential stores.
- Keep policy evaluation in the library and operating system I/O in the CLI. Neither output stream may echo untrusted input.
- Get agreement on new components, interfaces and trust boundaries before updating the design and implementing them.
- Work on a branch. Leave approval and merging to human maintainers. Never hand-edit a changelog.
