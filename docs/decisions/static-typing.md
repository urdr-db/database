# Static typing

Taken on 21 Nov 2026.

Urdr offers the optional XQuery feature `staticTyping` (package SA-14 of
`docs/work-packages/schema.md`): the analyzer works out the static type
of every expression, schema types included, and raises the static type
errors the feature requires (`XPTY0004`, `XPST0005` and others) before a
query runs. The feature is reported in the protocol handshake
(invariant 12).

When static typing applies to a query is a separate question (SA-D6).
With it off, every query compiles and runs as before (invariant 11).

The alternative was to leave the feature out, giving up its 75 QT3
tests, because pessimistic static typing rejects queries that would run
without error.
