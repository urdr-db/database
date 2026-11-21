# Static typing

Taken on 21 Nov 2026.

Urdr offers the optional XQuery feature `staticTyping` (package SA-14 of
`docs/work-packages/schema.md`): the analyzer works out the static type
of every expression, schema types included, and raises the static type
errors the feature requires (`XPTY0004`, `XPST0005` and others) before a
query runs. The feature is reported in the protocol handshake
(invariant 12).

It has two levels (decided the same day, SA-D6):

- **Sure-fail checks, always on.** Before any query runs, the analyzer
  rejects only expressions that would raise a type error whenever they
  are evaluated, such as `"abc" + 1`, as the specification allows without
  the feature, and warns about paths that can only return the empty
  sequence. This is what most processors do (Saxon, for example).
- **Strict static typing, on request.** The pessimistic checks of the
  `staticTyping` feature apply only when a query declares
  `declare option urdr:static-typing "on";` or the request asks for it.
  The QT3 runner asks for it on the tests that need the feature.

The "always empty" warnings show up in the language server
(`urdr-xq-lsp`), which marks the path while the query is written, and in
`EXPLAIN` output. Query results do not carry them, so the wire protocol
does not change (SA-D9).

A query that runs today keeps its meaning (invariant 11): a sure-fail
check never rejects an expression that the query could evaluate without
error.

The alternatives were strict typing for every query, as Microsoft SQL Server's XQuery does, which rejects many queries that run without error; strict typing on request with no checks otherwise; and leaving the feature out, giving up its 75 QT3
tests, because pessimistic static typing rejects queries that would run
without error.
