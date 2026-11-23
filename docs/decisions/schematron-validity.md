# When a Schematron check makes a document invalid

Taken on 23 Nov 2026.

A document is valid against a Schematron schema when no assert fails and
no report fires, leaving out the messages whose `role` marks them as
advice: `warning`, `warn`, `info`, `information` or `nonfatal`, case
ignored. This is
what `schematron::Report::is_valid` and `validate:schematron` (SA-13)
answer; the full SVRL report still lists every message (package SA-12 of
`docs/work-packages/schema.md`).

The alternatives were to count every failed assert and fired report,
which makes schemas that use reports for notes (as many do) mark good
documents invalid, or to count only failed asserts, which ignores the
reports that schemas such as TEI's use to flag errors.

`nonfatal` was added on 23 Nov 2026, at Martin's request: TEI's own
schemas (`tei_all.rng`) mark advice with `role="nonfatal"`, and counting
it made good TEI documents invalid.
