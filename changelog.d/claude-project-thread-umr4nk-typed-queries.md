- `urdr-xq-exec`, `urdr-xq-functions`: atomizing a node gives its typed
  value, so queries over validated documents compute with the schema's
  types (`FOTY0012` for element-only content); `fn:nilled`, `fn:id`,
  `fn:element-with-id` and `fn:idref` read the properties validation
  sets (SA-04, schema slice).
- `urdr-qt3-runner`: environments with schemas load them and validate
  their `strict` sources, so their tests run on typed documents (SA-07,
  schema slice).
