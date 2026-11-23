- `urdr-security`, `urdr-engine`: schemas on plain `http:` from listed sites
  are downloaded when the user agreed, told the dangers; protocol 1.8 adds
  `allow_http` to `Validate` and `DescribeSchema`, and `http_schemas` to their
  answers, listing plain `http:` schemas not downloaded so a client can ask.
  Copies downloaded over plain `http:` are marked (`SchemaCopy.plain_http`)
  and, once kept, used by everyone (SA-08, decision `schema-sources`).
- `urdr-shell`: `\http-schemas on|off` and `--allow-http-schemas`, with the
  warning. `urdr-client`: `set_allow_http_schemas`. `@urdr/client`:
  `allowHttp`, `httpSchemas` and `SchemaCopy.plainHttp`. `urdr-http-api`:
  `allow_http` and `http_schemas` on `/v1/validate`.
- `urdr-studio`: asks once per project, explaining the risk, before schemas
  are downloaded over plain `http:`, keeps the answer in the project (editable
  in its Edit dialog), and marks plain `http:` copies in Admin › Schema sites.
