# XSD version

Taken on 21 Nov 2026.

Urdr's validator follows XML Schema 1.1 in full from the start of the
schema awareness track (`docs/work-packages/schema.md`), including the
parts that need XPath: assertions (`xs:assert` and the `xs:assertion`
facet) and conditional type assignment (`xs:alternative`). Schemas written
for XSD 1.0 are read under 1.1 rules, as the atomic types already are
(decision D15).

XPath inside schemas runs through a trait that `urdr-xml-validate`
defines and the query engine implements, so the validator in layer 2
never depends on the evaluator in layer 5. Validation without that trait
still works for every schema that has no assertions and only uses the
XPath subset for type alternatives.

The alternative was XSD 1.1 without assertions and type alternatives at
first, adding them at the end of the track.
