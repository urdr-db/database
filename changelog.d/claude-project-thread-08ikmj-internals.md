- `docs`: internals pages for the engine (`docs/engine.md`: sessions,
  one worker thread per database, how a query and an update run, schema
  downloads) and the server (`docs/server-internals.md`: ALPN routing,
  channel binding, connection tasks and back-pressure, logs and
  metrics) and the HTTP API (`docs/http-api-internals.md`: the route
  table, Basic logins against SCRAM credentials, tokens, transactions
  without a connection), linked from `docs/internals/README.md`.
