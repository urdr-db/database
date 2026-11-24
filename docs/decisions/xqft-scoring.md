# Full Text suite score never counts unsupported-feature errors

Taken on 24 Nov 2026 by Martin, for work package FT-06.

W3C Full Text lets an implementation leave out optional parts and say so
with an error (`FTST0001` to `FTST0007` and `FTST0010` to `FTST0015`), and
the test suite accepts those errors as alternatives to the right answer.
Urdr's runner never counts them as passes: Urdr offers every optional part
and advertises Full Text in the protocol handshake, so the 85% target
measures what users actually get. Other errors the catalog lists, such as
`FTST0008` for a stop-word list that does not exist, still pass. See
`docs/testing/xqftts.md`.

Other option considered: grading as the suite allows, which scores higher
but can hide refused features.
