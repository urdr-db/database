- `docs`: internals pages for the engine (`docs/engine.md`: sessions,
  one worker thread per database, how a query and an update run, schema
  downloads) and the server (`docs/server-internals.md`: ALPN routing,
  channel binding, connection tasks and back-pressure, logs and
  metrics) and the HTTP API (`docs/http-api-internals.md`: the route
  table, Basic logins against SCRAM credentials, tokens, transactions
  without a connection) and XSLT (`docs/xslt.md`: how stylesheets
  compile into the shared XQuery tree) and Studio
  (`docs/studio/architecture.md`: the editor, completions, what stays in
  the browser, the bundled guide), linked from `docs/internals/README.md`.
