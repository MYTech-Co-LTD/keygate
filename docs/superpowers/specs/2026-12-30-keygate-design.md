# KeyGate design

**Status** — This tree includes the offline preview, test-only approval model, synthetic macOS isolation experiment and twenty-one [M4](#m4--personal-mac-executor-model) scenarios. No live credential handling, installation or provider integration is approved.

## What the operator wants

A developer asks a coding agent to configure a deployment credential for one GitHub repository. The developer wants to check the destination and keep the credential out of the conversation, project files, shell, diagnostics and agent-controlled browser. The team wants a record of the action without a copy of the value.

Start by answering one question without handling any secret. Would this reference, at this revision, match the operator's policy for this exact destination?

## Trust boundaries

| Component | May handle | Must never receive or decide |
| --- | --- | --- |
| Agent, its code and its browser | Public tool descriptions, opaque references and bounded results | Credential values, vault keys, operator sessions or authority to approve |
| Operator application | Trusted identity, local policy, destination review and device enrollment | Approval claims from a workspace file or an agent |
| Customer-controlled executor | Verified operations and the minimum credential material needed to perform them | Arbitrary scripts, URLs or browser selectors supplied by an agent |
| Personal or organization vault | Separately protected values, versions and recovery material | Instructions from a model |
| Optional coordination service | Ciphertext, routing and limited audit metadata | Independent decryption rights or authority to expand a local grant |
| Approved receiving service | Exactly the credential intentionally delivered to it | The source vault or unrelated credentials |

The executor and its policy must be protected from the agent by the operating system or separate compute. A second process under unrestricted control of the same user does not provide this property. A compromised executor, device administrator, software update or receiving service is outside this guarantee. Treat the source and receiver as separate security boundaries.

### Personal and team storage

A personal vault starts on a trusted device. Use platform-protected key storage and established, reviewed encryption libraries. Make encrypted synchronization optional. Enrolling another device requires an existing trusted device or a user-held recovery mechanism. An account reset alone cannot unlock the vault. Losing every recovery path can mean losing access.

An organization can keep its current secret store. Members with permission to use a credential submit operations to an independently managed executor. They never receive a decryptable copy. Separate personal vaults from organization administration and recovery. A user who can decrypt a value must be treated as a reader.

Every executor binds a task to a verified tenant, principal and project. Keep execution identities, encryption context, jobs, caches and audit access tenant-scoped. Reject requests without a verified context. Recheck membership at execution time. A disconnected node cannot accept a new job on the strength of stale permissions.

## M1 · Offline GitHub delivery preview

The Rust CLI reads a strict, bounded JSON request from standard input. The human selects a separate local policy fixture. Both use synthetic data. The fixture supplies a simulated identity. Anyone who controls it controls the simulation. A preview is never proof of identity, an approval or a bearer capability.

The only operation is a proposed GitHub Actions secret write. The source identifies one tenant, project, credential alias and immutable revision. The destination pins the GitHub repository ID and expected owner/name, the secret scope, an environment when applicable, and an uppercase secret name. A repository secret and an environment secret with the same name are different destinations.

The policy names the current tenant, project and principal. Each rule binds one principal, exact source and exact destination to a match or required review. Reject ambiguous or duplicate rules. There are no implicit wildcards. Reject client-supplied approvals, identity overrides, raw value fields, endpoints, duplicate or unknown fields, malformed identifiers and oversized input. Deny by default. Do not disclose which part of a denied request differed.

| CLI result | Exit | Meaning |
| --- | --- | --- |
| `match` | 0 | A simulated rule matches. Nothing was sent. |
| `review` | 2 | A matching rule would require an independent decision. |
| `deny` | 3 | No applicable grant exists in this context. |
| `invalid` | 4 | The input, invocation or policy could not be validated. |

Return a fixed decision envelope with a preview marker. Do not print the input, paths, parse errors or credentials. The tool does not read a vault, inherit authority from the GitHub CLI, open a browser, write an audit file or contact a service. Test real process exit codes and both output streams using synthetic fixtures.

## M2 · Offline one-time approval

Model a single review session inside the Rust library's tests. The test harness plays the operator and the caller using synthetic identities. It controls the current policy, reviewer and a monotonic clock. There is one outstanding operation per session. No approval data enters the CLI, public library API, JSON documents, disk or network. The normal build excludes the model.

Only an explicit event from the designated reviewer can approve a request. The reviewer must differ from the simulated caller. Reuse the [preview contract](../../preview.md) and require a current `review` decision. A `match` remains a preview and cannot start an attempt. Bind approval to the caller and the complete parsed delivery, including tenant, project, alias, revision, operation, repository ID and name, scope, environment and secret name. JSON formatting is immaterial. A second valid rule cannot be substituted for the approved one.

| Current state | Event and checks | Next state |
| --- | --- | --- |
| Idle or resolved | Reviewer approves an eligible delivery | Approved with a fresh in-memory identity and deadline |
| Approved | Reviewer revokes that approval, its deadline is reached, or the policy fixture is replaced | Idle |
| Approved | Under one lock, check the approval identity, caller, time, current policy and delivery, then consume the approval | In flight with a distinct attempt identity |
| In flight | The original attempt reports a known outcome | Resolved as applied or not applied |
| In flight | The original attempt reports a lost response | Unknown |
| Unknown | The reviewer reconciles that exact attempt with a known outcome | Resolved as applied or not applied |

The test clock starts at zero. A grant lasts 30 logical ticks, excluding the deadline. This is a fixture constant with no production time unit. Reject clock rollback and a deadline that would overflow. Treat every policy replacement as a new generation, even if the old policy is later restored. Invalid events leave the current operation unchanged. Concurrent consumption and revocation share the same lock. The first valid transition wins.

No response leaves the attempt in flight. Neither an in-flight nor an unknown attempt permits a retry or a second approval. Time, revocation and policy replacement cannot clear those states. Both known outcomes retire the attempt. Even a confirmed non-write requires a fresh independent approval before trying again. The model never sends a request.

This experiment covers a single session in a single process. Handles exist only as distinct allocations inside the test. Starting another session or restarting the process discards any coordination between them. The model cannot authenticate a reviewer, protect its own memory from the agent, establish an actual provider result or survive a crash. A live executor will need independent identity, isolation, durable coordination and trusted reconciliation before any real delivery.

## M3 · macOS isolation experiment

Test one question independently of the approval model. Can a restricted process propose one fixed delivery and receive a bounded response while the OS denies it access to the bytes being moved? This is a disposable test. It adds no command, runtime dependency, daemon, account or credential store to KeyGate.

The trusted test driver compiles two Rust fixtures, creates a private temporary directory and prepares a fresh synthetic marker. It supplies a public request and an independent operator fixture. It starts the two programs with clean environments, different OS file permissions and one inherited local channel. There is no listening socket or shared credential. Both roles must observe an OS permission error on a loopback bind. The driver checks the private result and the complete response, then removes the directory.

| Role | Allowed for this test | Required denials |
| --- | --- | --- |
| Agent fixture | Read the public request, send one proposal, receive one fixed reply | Read or modify the private source, approval or result. Modify the public input. Open a network listener. |
| Executor fixture | Read the private approval and source. Create one fixed result with exclusive creation. Reply over the inherited channel. | Modify the approval or source, read the agent input file, accept caller-supplied paths or start a network listener. |

The only permitted operation is the **exact bytes** of the checked-in [staging request](../../../examples/environment.json). The independent approval must equal the same fixture. This intentionally narrow test rejects even reformatting. The [preview contract](../../preview.md) still compares parsed values. The executor never treats a preview decision as approval. Neither the agent nor its message selects a path, executable, website or provider.

| Condition | Reply | Effect |
| --- | --- | --- |
| Missing or different approval, changed request, more than 4,096 bytes or occupied destination | `blocked` | No new copy and no overwrite |
| Exact proposal and approval, exclusive creation and complete local copy | `simulated` | One private result with the synthetic marker |
| Failure after reserving the destination | `unknown` | Keep the reservation. No automatic retry. |

Each reply is one ASCII word followed by a newline. Dropped or malformed replies give no evidence of success. The driver must fail the test on unexpected process output, missing restrictions or timeouts. No marker, raw error or file content belongs in diagnostics.

Local tests use different sandbox profiles under one ordinary user. A separate check on an ephemeral GitHub-hosted Mac also starts the agent under a different unprivileged user. Only that test switches identity. The executor stays unprivileged. No application code runs as root. Use the same GitHub Actions job as the offline release test.

The macOS manual marks `sandbox-exec` deprecated. Use it only for this experiment. A controlled fixture cannot establish isolation for an unrestricted coding agent, a compromised driver or an untrusted build. Neither a single temporary directory nor a single test user demonstrates tenant separation or crash recovery. The [Apple sandbox documentation](https://developer.apple.com/documentation/security/app-sandbox) and [guidance on privileges](https://developer.apple.com/library/archive/documentation/Security/Conceptual/SecureCodingGuide/Articles/AccessControl.html) inform later design work. A production boundary requires separate approval and verification.

## M4 · Personal Mac executor model

What can the executor safely do after a restart if it cannot tell whether the recipient acted? The [M4 specification in Chinese](2026-12-30-personal-mac-executor.zh-CN.md) defines 38 acceptance criteria. The [first seven scenarios](../../testing-handbook.md#first-seven-m4-scenarios) exercise normal delivery, revocation and five interruption points. Two [confirmation scenarios](../../testing-handbook.md#interrupted-confirmations) test whether the writer stops across destinations. Two [rollback scenarios](../../testing-handbook.md#missing-and-rolled-back-records) cover missing, damaged or stale records. Two [reconciliation scenarios](../../testing-handbook.md#independent-reconciliation) cover independent findings and late events. Two [lifecycle scenarios](../../testing-handbook.md#upgrades-uninstall-and-reinstall) cover upgrades, an uninstall and a reinstall. Two [handoff scenarios](../../testing-handbook.md#invalidation-and-verified-restore) ask what may be handed off after an invalidation, a lost contact or a verified restore. T01 replays the four offline sample classes with the command-line process tests, and one [step case](../../testing-handbook.md#sample-replay-and-step-order) asks whether an early, repeated or late confirmation can advance a write. Two [tenant scenarios](../../testing-handbook.md#renamed-requests-and-another-tenant) keep a reservation across renamed requests and another tenant. The Rust test harness models one active operation, a local record and an independent register in memory. The other 17 criteria remain open.

### Who can decide

Model one low-privilege service that owns policy and attempt records, handles one proposal at a time and rejects new work while busy. A single writer simplifies recovery. The tradeoff is that the process handling incoming proposals can also access synthetic material. An agent can propose a destination but cannot approve, supply a credential, choose an endpoint or clear a reservation.

A separate operator application would display the independently resolved caller, reviewer, tenant, project, operation, exact source revision, provider account, destination, policy generation, expiry and single-use limit. An agent can start a signed program. Require independent evidence of an active, unlocked session, the reviewer's authority and explicit consent to the displayed operation.

Disable local execution if the agent has administrator privileges, can control the approval session or can modify protected state. Refuse a destination if the agent can alter any workflow, script, approval rule or runner that can use the delivered credential.

### What survives a restart

1. Recheck current authority and the exact operation. In one simulated transaction, consume the approval, record the attempt, reserve the destination and advance its sequence. A separate simulated record outside the restored copy must confirm the change before any material is read.
2. Recheck the operation before reading and before handing off to the simulated receiver. Revocation stops any remaining step. A consumed approval stays spent.
3. On restart, first establish that the records are complete and current and that no previous writer can still send. If that evidence is missing, stop all writes. A local copy restored alongside its confirmation can look consistent while both are stale.
4. With trustworthy state, keep a consumed attempt without a confirmed result **unknown**. Keep its destination reserved across changes of request ID, alias, revision or tenant. Accept only a verified outcome for that exact attempt after outstanding writes have ended. A different tenant must learn nothing about the prior request.

The model keeps the receiver's observations outside the service. The test driver can distinguish a stop before dispatch from a lost reply after a write. The recovering service may see exactly the same record in both cases. Neither case permits an automatic retry.

T27 and T28 distinguish the destination sequence from the commit number in the independent register. Consumption advances both. Saving a result advances only the commit number. Mark a change in progress before replacing the local record. The register must match the confirmation to the pending commit and the exact local contents. An unfinished change blocks new proposals, reads, handoffs and result publication. Across an interrupted atomic replacement the driver checks both the old and the new local image. Neither image can resolve an incomplete registration on its own.

T29 and T30 distinguish a verified installation with no attempts from a missing or unreadable store. Recovery preserves the supplied image. It must never initialize a store. Compare the installation, commit number, policy contents and generation, and every attempt including its result. A policy replacement advances the commit and generation even without another attempt.

The trusted test driver can provide or withhold evidence of the latest confirmed state from outside the restored pair. It captures that evidence at installation and confirmation, never by copying either input during recovery. The writer sees no history of the receiver or the rollback. Without that independent evidence even two equal records require a stop. This tests a decision under an explicit assumption. How to obtain such evidence on a real Mac remains open.

T31 and T32 keep one active operation and retain earlier attempts in the confirmed snapshot. After a verified restart has discarded the previous sender, an unknown attempt still reserves its destination. A different eligible destination can proceed. In these fixed fixtures, the same secret name at repository scope and at environment scope refers to two different locations. Each location has its own sequence.

Independent review requires current authority for the original tenant and project, an exact finding for the selected attempt, and separate evidence that its writes have ended. Check the installation, operation, attempt, destination sequence, full delivery and unresolved reservation together. Save the outcome through the usual commit and confirmation steps. Review never sends anything. Reject old events while another operation is active, including a later attempt for the same location. A busy writer rejects proposals without queuing them.

T33 and T34 add what an instance needs before it may run. When an instance starts, the driver supplies two observations from outside the restored pair: the registration of this build is in force, and no earlier instance can still send. An instance that starts without either never runs. An upgrade or an uninstall stops the earlier instance first, and the driver stops it as well when it is unclear whether that happened. A stopped instance drops its live step, loaded sample, unsaved reply and marked change, and it never resumes. A later registration therefore cannot revive its material. An upgraded build operates a record only in its own format. It may migrate a record exactly one format behind through the usual registered change and keeps every attempt and reservation. An interrupted migration leaves the same unfinished states as T27 and T28, and a later instance does not resume it. Only independent evidence of the landed record lets a writer continue. The unresolved destinations then stay reserved. An uninstall leaves the record, register and evidence intact. A reinstall that claims a new installation is refused without proof that nothing preceded it. A reinstall of the preserved history finds the unresolved destination still reserved. The model cannot show that a real instance stops without its cooperation. A real registration check, an account review and proof that an earlier instance has ended remain open.

T15 and T37 use the same model without adding to it. An invalidation observed after the material is read ends the live step, so nothing is handed off and the destination stays reserved. A handoff that gets no definite conclusion counts as one handoff. Its reservation survives restarts and nothing is sent again. A restore needs the latest independently confirmed record, the registration and the end of earlier instances. With all three, a destination without a result stays reserved. A destination with a confirmed non-write accepts none of the earlier permits, including a permit approved just before the interruption. A new approval sends exactly once, and the reserved destination is unchanged afterwards. T35 stays open. The model has no output, log, audit or crash-report surface that could carry a marker, so verifying it needs an approved design for those surfaces.

T18 and T19 add a second tenant to the same record. The snapshot keeps one policy and generation for each tenant and project. An instance runs with one tenant's policy and sees only the attempts of its own tenant and project. A location is still occupied once for all tenants: an unresolved attempt from another tenant blocks a new proposal at that location with the same refusal as any other ineligible request and records no new attempt. A known result does not hide another tenant's unresolved reservation. Another tenant's query shows none of that tenant's records. Proposing the same location again with a different alias, revision, receiving account, repository name, project or tenant never adds a handoff or a write and never clears the reservation. When two scopes are independent, a same-name item at the other scope still needs a new approval and writes once. Only a policy naming that same tenant and project may replace its entry, and only while the scope holds no unresolved attempt. A policy replacement changes only the calling tenant and project.

T01 gives the offline table its acceptance record. The four sample classes return one fixed line each with the preview marker, an empty error stream and the documented exit code. The program has no networking code. The network-restricted job runs that test with networking denied. It cannot show that no connection was attempted, and it counts no sends. T16 uses the existing model. At every stage of one write it tries each step that could advance the write: landing the consumption, confirming a receipt, reading, handing off, accepting a reply and saving. Before each handoff it also offers a reply that names the current attempt. None advances early, again or late, and none changes a record, an observation, the held step or the driver's notes. A second write at the same destination refuses the reply and the receipts of the first while its own consumption and result await confirmation. Only then does it accept the current receipt. The case counts every step it tries.

The operator application, dedicated OS account, durable store and independent recovery evidence remain proposals. This stage leaves the preview contract and M2 and M3 experiments unchanged. It grants no permission to install software, access a keychain, call a provider or control a browser.

## Live delivery after offline modeling

1. Authenticate the caller outside the agent workspace. Resolve the tenant and project from the authenticated session. Resolve the recipient using the executor's own trusted provider configuration.
2. Enforce the exact source, revision, operation and recipient. The operator can approve a single action on a trusted display. Bind approval to all of these fields, the principal, a short lifetime and one use. Reject changed requests. Recheck policy and atomically consume the approval before accessing a credential.
3. Resolve the source inside the trusted executor. Use a narrowly scoped GitHub App identity and the public key fetched from the verified destination. Use GitHub's supported encryption process. Never accept a key or endpoint from the agent.
4. Send the encrypted value directly to GitHub. Return a typed acknowledgement. A successful write confirms the write only. A separate trusted integration check is needed to establish that the credential works.
5. Record a tenant-scoped event with opaque identifiers, policy version, decision and result. Exclude request bodies, values, headers, cookies, screenshots and raw provider errors. If the response is lost after sending, report an unknown outcome and require reconciliation before another write.

A delivered credential is now under the recipient's control. GitHub Actions jobs able to use it can expose it. Protect privileged workflows, the scripts they execute, reviewers and runners. Prefer short-lived workload identity where the receiver supports it. Revoking future deliveries cannot retract an existing copy. Rotate or revoke it at the issuer.

## Browser-only services

Use a reviewed, site-specific adapter in an isolated browser before opening any page that may display a credential. Verify the service, account, project and recipient. Keep browser state, debugging, clipboard, screenshots and recordings inaccessible to the agent. Stop on a changed origin, unexpected form or ambiguous account. An unsupported site requires manual work in a separate trusted environment. A generic fill-by-selector tool is out of scope.

## Release boundaries

| Stage | Evidence required to move forward |
| --- | --- |
| Offline preview | [T01](../../testing-handbook.md#sample-replay-and-step-order) with deterministic CLI results, rejection tests for tenant and target changes, bounded input, clean diagnostics and isolated CI |
| Offline approval model | Independent review of synthetic approval, exact binding, expiry, revocation, concurrent consumption and reconciliation tests. The CLI remains unchanged. |
| macOS isolation experiment | Controlled access and denial checks in both processes, exact responses, private result verification, separate user on a hosted Mac and independent review |
| Personal Mac executor model | [T08, T14 and T22–T26](../../testing-handbook.md#first-seven-m4-scenarios) with separate observations of reads, handoffs and receiver writes. [T27 and T28](../../testing-handbook.md#interrupted-confirmations) with incomplete confirmations. [T29 and T30](../../testing-handbook.md#missing-and-rolled-back-records) with missing or stale records. [T31 and T32](../../testing-handbook.md#independent-reconciliation) with independent review and delayed events. [T33 and T34](../../testing-handbook.md#upgrades-uninstall-and-reinstall) with interrupted upgrades and a reinstall. [T15 and T37](../../testing-handbook.md#invalidation-and-verified-restore) with an invalidation after a read and a verified restore. [T16](../../testing-handbook.md#sample-replay-and-step-order) with early, repeated and late confirmations. [T18 and T19](../../testing-handbook.md#renamed-requests-and-another-tenant) with changed requests and another tenant. Passing these cases cannot establish OS isolation, crash durability or readiness for live use. |
| Local executor and vault | Independent review of isolation, enrollment, recovery, grants, revocation, replay handling and crash behavior with test material |
| GitHub delivery | A disposable test destination, scoped provider identity, proof of correct destination binding and separate verification of downstream workflow isolation |
| Agent and browser adapters | An authenticated narrow tool surface, no generic shell or secret export, separate browser session and manual fallback tests |
| Team and sync | Tenant separation tests across storage, queues, devices and recovery, plus documented export, deletion and offline behavior |

The later stages require separate design and review before implementation. No stage requires a hosted account for local use.

## References

- [GitHub Actions secret endpoints](https://docs.github.com/en/rest/actions/secrets) and [client-side encryption](https://docs.github.com/en/rest/guides/encrypting-secrets-for-the-rest-api)
- [GitHub Actions security guidance](https://docs.github.com/en/actions/reference/security/secure-use)
- [OWASP guidance for AI agents](https://cheatsheetseries.owasp.org/cheatsheets/AI_Agent_Security_Cheat_Sheet.html) and [multi-tenant applications](https://cheatsheetseries.owasp.org/cheatsheets/Multi_Tenant_Security_Cheat_Sheet.html)
- [OWASP transaction authorization guidance](https://cheatsheetseries.owasp.org/cheatsheets/Transaction_Authorization_Cheat_Sheet.html) on expiry, operation binding and single use
