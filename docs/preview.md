# Preview format

Run `keygate preview --policy FILE < REQUEST.json`. Select a regular local policy file. The final path component cannot be a symlink or the literal `-`. Redirect a file or pipe one request to standard input, then close the stream. Interactive input is rejected.

The operator supplies the simulated identity through the policy fixture. The request may describe only a delivery. Neither document should contain a real credential. The program checks structure and identifiers, so it cannot tell whether someone has pasted sensitive information into an otherwise valid alias.

## Request

The [repository example](../examples/repository.json) contains all required request fields.

```json
{
  "operation": "github.actions.set_secret",
  "source": {
    "tenant": "orchard",
    "project": "orders",
    "alias": "deploy",
    "revision": 7
  },
  "target": {
    "repository_id": 42001,
    "repository": "orchard-demo/orders",
    "scope": "repository",
    "name": "DEPLOY_TOKEN"
  }
}
```

For an [environment secret](../examples/environment.json), change `target.scope` to `"environment"` and include `target.environment`. For a repository secret, omit the environment field entirely. An explicit `null` is invalid. There is no organization-wide scope, raw secret field, custom API host, credential, callback or approval flag.

## Policy

The [policy example](../examples/policy.json) defines one `context` with `tenant`, `project` and `principal`. Each member of the `rules` array contains exactly three fields.

| Field | Contents |
| --- | --- |
| `principal` | One simulated caller identifier |
| `delivery` | A complete request, using the enclosing context's tenant and project |
| `decision` | Exactly `"match"` or `"review"` |

The engine checks every rule, including those for other principals. Any malformed rule or repeated principal and delivery pair invalidates the whole policy. Two principals may have different rules for the same delivery. An empty rule list is valid and always denies.

A valid request must match the current principal's rule exactly. Matching uses parsed values, so field order and JSON whitespace do not matter. All identifiers are case-sensitive. No implicit scope, normalization, wildcard, fallback or rule priority applies. A mismatch yields the same denial regardless of which field changed.

## Limits

Both inputs use UTF-8 JSON. Each must contain one object with no trailing values. Additional or duplicate keys, arrays in place of records, unknown operations and wrong data types are invalid. Byte limits include surrounding whitespace. These conservative rules describe the preview's accepted subset of GitHub naming conventions.

| Field | Accepted values |
| --- | --- |
| Request / policy / rule count | At most 4,096 bytes / 65,536 bytes / 128 rules |
| `operation` | `github.actions.set_secret` |
| Tenant, project, principal, alias, environment | 1–63 ASCII characters. Start with a lowercase letter. Use lowercase letters and digits, with single hyphens between words. |
| Revision and repository ID | Positive unsigned 64-bit JSON integers, without quotes, decimals or exponents |
| Repository | Exactly `owner/name`. Owner uses 1–39 lowercase letters or digits with single internal hyphens. Name uses 1–100 lowercase letters, digits, dots, underscores or hyphens. Start and end with a letter or digit. No consecutive dots. |
| Secret name | 1–64 uppercase ASCII letters, digits or underscores. Start with a letter. The `GITHUB_` prefix is reserved. |

## Results

On a writable stdout, one invocation yields one JSON line containing `mode` set to `preview` and a `decision`. No input data is echoed. The process exits with 0 for `match`, 2 for `review`, 3 for `deny` or 4 for `invalid`. Invalid input, bad invocation and read failures share the last result. A failed output write exits with 4 and may leave no complete line. Treat any inconsistent or incomplete outcome as a failure.

`keygate --help` and `keygate preview --help` print usage text and exit with 0. The CLI never writes to GitHub. There is no execution step behind a successful exit.
