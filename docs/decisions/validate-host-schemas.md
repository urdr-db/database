# `validate` also uses the host's schemas

Taken on 25 Nov 2026, from the maintainer's answer on a decision card.

- **Choice.** An XQuery `validate` expression looks for the declaration
  of the node it validates in the in-scope schema definitions first, and
  then in the schemas the host has loaded
  (`DynamicContext::validation_schemas`). Those schemas also resolve the
  node's `xsi:type` attributes. They are a fallback for validation only:
  a name written in the query, such as `validate type T` or
  `element(*, T)`, still needs `import schema`.
- **Why.** The QT3 test `validate-as-107` validates against its
  environment's schema without importing it. The specification speaks
  of the in-scope schema definitions only, so this goes beyond it in
  the direction the test expects; queries that import their schemas
  behave as before.
- **Server.** The server supplies no such schemas yet. Which of a
  database's schemas it would offer is a later decision; it must not
  bring back the search by namespace that decision
  `query-schema-import` rejected.
- Rejected: leaving the test failing as a departure.
