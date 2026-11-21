# Validation functions

Taken on 21 Nov 2026.

Queries run RELAX NG, Schematron and DTD validation through Urdr's own
functions in the namespace `urn:urdr:validate` (conventional prefix
`validate`), as full-text search uses `urn:urdr:ft` (decision
`fulltext-functions`). Each language has a function that answers valid or
not and one that returns a report: `validate:rng`, `validate:schematron`
and `validate:dtd`, with `-report` forms. Schematron reports are SVRL;
the others use one small report format of Urdr's, which can be returned
as JSON (decision `xml-to-json`). Exact signatures are set in package
SA-13 of `docs/work-packages/schema.md`.

XSD keeps the standard `validate` expression of XQuery. Collections can
also check documents on store against any of the four languages (SA-08).

The alternatives were BaseX's validation module names and signatures, or
checking on store only, with no functions.
