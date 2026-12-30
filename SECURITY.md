# Security policy

## Current scope

KeyGate is an early research and development project. There is no supported production release. The current code evaluates synthetic requests against a local policy file. It never needs a token, user account, browser profile or live secret store.

Someone who can edit the policy can change the result. An agent can invent a result. Do not use the exit status or output as authorization for a real write. Do not give a privileged service arbitrary policy paths, run this command with elevated permissions or pass real credentials as input.

## Private reports

Please use [GitHub private vulnerability reporting](https://github.com/MYTech-Co-LTD/keygate/security/advisories/new). The maintainers can discuss a fix privately there. Avoid public issues, pull requests, discussions and public links for sensitive reports.

Include the affected revision and platform, expected and actual behavior, impact and the smallest reproduction using fictional data. Replace sensitive identifiers as well as values. Keep tokens, browser traces, cookies, customer information, screen recordings and unredacted logs out of reports.

If an actual credential has already been exposed, revoke or rotate it at the issuer promptly and notify its owner. Deleting a file or comment cannot recall previously copied values.

## Boundaries under development

The [design](docs/superpowers/specs/2026-12-30-keygate-design.md) distinguishes the offline preview from proposed vault, approval, browser and team services. Future designs need independent review before use with real credentials. This project has no production security certification.
