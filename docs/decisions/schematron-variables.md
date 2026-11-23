# Scope of Schematron variables

Taken on 23 Nov 2026.

A Schematron variable (`sch:let`) declared in the schema, in the phase
that runs or in a pattern is global: every expression of every pattern
can use it. No two global variables may share a name, except that a
phase's variable replaces one of the schema's. A rule's variables are
local to the rule. This is the reading of the 2016 edition and what
SchXslt does (package SA-12 of `docs/work-packages/schema.md`).

The alternative was the 2020 edition's reading, where a pattern's
variable is local to its pattern and may hide a schema variable of the
same name. The Schematron conformance suite tests both readings and so
contradicts itself; following the 2020 reading would fail three of its
cases instead of one and leave SA-12 under its 90% bar, and SchXslt, the
reference for TEI's golden SVRL, follows the 2016 one.
