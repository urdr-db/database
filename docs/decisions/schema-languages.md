# Schema languages

Taken on 21 Nov 2026.

The schema awareness track (`docs/work-packages/schema.md`) covers all
four schema languages decision 20 lists, not XSD alone: XSD 1.1, RELAX NG
(XML and compact syntax), ISO Schematron and DTD validation. All four live
in `urdr-xml-validate` behind one entry point: load a schema, validate a
tree or a stream of parser events, get errors with paths back. Only XSD
gives the data model typed values; DTD gives IDs; RELAX NG and Schematron
answer valid or not.

This keeps decision 20's list and brings it forward from Phase 2. The
alternative was XSD only in this track, with the other three in a track
of their own later. TEI publishes its schemas mainly as RELAX NG and
Schematron, so the other three serve TEI projects directly.
