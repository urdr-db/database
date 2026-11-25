- `docs`: a user guide for scripts that use the HTTP API from Python, R
  or `curl` (`docs/guide/http/`): certificates and token logins, a small
  Python helper, queries and answer formats, documents with `ETag` and
  `If-Match`, transactions, errors and retries, and a complete example
  script. The raw-output examples in "Your first database" and the HTTP
  API reference now declare the `output` prefix, without which the
  query fails with `err:XPST0081`.
