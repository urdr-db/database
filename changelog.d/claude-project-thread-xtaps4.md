- `urdr-engine`: `ft:search` with a full-text index now uses the default
  value of an external variable the request leaves out, instead of
  finding nothing; a default that is not a literal is searched directly.
- `urdr-xq-analyze`: calling an unknown `ft:` function, such as eXist-db's
  `ft:query`, fails with an `XPST0017` message that names `ft:search`,
  `ft:score` and `ft:snippet` and shows how to rewrite `ft:query`.
