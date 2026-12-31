# Synthetic macOS isolation experiment

Follow [the M3 design](../specs/2026-12-30-keygate-design.md#m3--macos-isolation-experiment) and [issue #6](https://github.com/MYTech-Co-LTD/keygate/issues/6). Keep all executable fixtures outside the production crate. The test driver controls the directory, programs, operator input and expected result. No real credentials, browser, server or installation are needed.

## Wave 1 · Define the boundary

1. Specify the roles, exact operation, outcomes and failure cases before writing the programs.
2. Verify the existing [checks](../../testing-handbook.md) on the clean starting tree. Preserve the approval model, the public CLI and the dependency lockfile.

## Wave 2 · Test the two processes

1. Write a macOS test driver that requires both roles, one proposal and fixed replies. Demonstrate that an absent or unrestricted fixture cannot pass.
2. Compile the Rust fixtures with the local toolchain. Use explicit OS restrictions, an inherited channel, clean environments and bounded reads. Test only temporary synthetic files.
3. Verify the allowed copy and private result. Reject different requests and approvals, changed scope, oversized input, injected fields, repeat attempts and retries after an uncertain result. Make the driver fail on unexpected output or missing denials.
4. Run the full local suite and an independent review. Repeat with a different user only on a disposable hosted runner.

## Wave 3 · Hosted verification

1. Update both CI manifests and regenerate the workflow. Use the existing GitHub-hosted macOS job. Require the distinct-user mode in CI.
2. Document how to run the ordinary-user experiment and its limits. Never ask local contributors to grant administrative access.
3. Re-run all checks, compare the proposed merge tree with the local tree and verify the job logs for both isolation modes. Leave final approval and merging to human maintainers.
