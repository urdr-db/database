# Validation (`urdr-xml-validate`)

This crate will check documents against XSD 1.1, RELAX NG, Schematron and
DTD schemas (decision `schema-languages`), and give validated documents
their types. The plan is the "schema awareness and validation" track in
`docs/work-packages/schema.md`. This page says what works today.

## XSD: reading schemas (SA-01, first part)

`xsd::load` takes schema documents, parsed by `urdr-xml-parse`, and builds
one `xsd::Schema` from them: the schema's components with every name
resolved. Components point at each other by index into the schema's
tables, so an element whose type contains the same element needs no
reference cycle. Every type in the table has a `TypeAnnotation`, the
object that validated nodes will link to (decision `type-annotations`).

What it reads so far, which is what the QT3 `atomic` schema needs:

- global and local element declarations (`name`, `ref`, `type`, an inline
  complex type, `form`, `minOccurs`, `maxOccurs`, `nillable`);
- global and local attribute declarations and uses (`name`, `ref`, `type`,
  `form`, `use`), and the four built-in `xsi:` attributes;
- named and anonymous complex types with `xs:sequence`, `xs:choice` and
  `xs:all` (nested), `mixed`, and simple content extending a simple type;
- the built-in types, including the list types `xs:NMTOKENS`,
  `xs:IDREFS` and `xs:ENTITIES`;
- several schema documents with the same or different target namespaces,
  with names resolved across them;
- conditional inclusion (`vc:minVersion`, `vc:maxVersion`,
  `vc:typeAvailable`, `vc:typeUnavailable`, `vc:facetAvailable`,
  `vc:facetUnavailable`), as an XSD 1.1 processor.

Everything else (`xs:simpleType`, `xs:include` and `xs:import`, model
groups and attribute groups, wildcards, `xs:complexContent`, default and
fixed values, substitution groups, assertions, identity constraints and
the rest) gives `SchemaErrorKind::Unsupported`, never a schema that
silently leaves it out. A schema that breaks a rule the reader checks gives
`SchemaErrorKind::Invalid` with the name of the constraint, as the
specification writes it (for example `src-resolve` or
`p-props-correct.2.1`).

Not checked yet: that each schema document is valid against the schema
for schema documents (unknown attributes, bad names, misplaced
annotations), and most component constraints. Such schemas are accepted
today. The W3C suite report (`docs/testing/xsdtests.md`) counts them as
failures.

Instances are not validated yet (SA-03).
