# Validation functions (SA-13)

Queries check documents against RELAX NG and Schematron schemas with
Urdr's functions in namespace `urn:urdr:validate` (decision
`validation-functions`), whose prefix `validate` every query has
predeclared. XSD keeps XQuery's own `validate` expression
(`docs/query/evaluation.md`).

| Function | Result |
| --- | --- |
| `validate:rng($doc as node(), $schema as item())` | `true` when `$doc` is valid against the RELAX NG schema |
| `validate:rng($doc, $schema, $options as map(*))` | The same; option `syntax`: `xml` (the default) or `compact` |
| `validate:rng-report($doc, $schema)`, `validate:rng-report($doc, $schema, $options)` | A `validate:report` element (below) |
| `validate:schematron($doc as node(), $schema as node())` | `true` when no assert fails and no report fires, leaving out messages whose role is `warning`, `warn`, `info`, `information` or `nonfatal` (decision `schematron-validity`) |
| `validate:schematron($doc, $schema, $options as map(*))` | The same; option `phase`: the phase to run (`#ALL`, `#DEFAULT` or a phase id) |
| `validate:schematron-report($doc, $schema)`, `validate:schematron-report($doc, $schema, $options)` | The SVRL report, an `svrl:schematron-output` element |

`$doc` is a document or element node. The schema is a document or element
node: a RELAX NG grammar in XML syntax, or, with `syntax` set to
`compact`, a string holding a compact syntax schema; for Schematron, an
ISO `sch:schema`, or a RELAX NG grammar whose embedded Schematron rules
then run (as TEI's `tei_all.rng` carries them). Schematron's XPath runs
on the query engine. Schemas given by name or URI come with stored
schemas (SA-08); until then a string schema without `syntax` fails with
`urdr:NIMP0001`. Includes in a schema are not followed yet. Loaded schemas
are kept in a small cache keyed by the schema node, so checking many
documents against one schema reads it once.

A RELAX NG report lists every error with the path of the element or
attribute:

```xml
<validate:report xmlns:validate="urn:urdr:validate" valid="false">
  <validate:error path="/book/@year">the value 'MCDX' of attribute 'year' is not valid</validate:error>
</validate:report>
```

```xquery
for $ed in collection("editions")
where not(validate:rng($ed, doc("schemas/tei_all.rng")))
return document-uri($ed)
```

Errors: `urdr:VALS0001` when the schema is not correct (with the reason
and place), `urdr:VALS0002` when a Schematron schema cannot run (an
unknown phase, a dynamic error in a rule), `XPTY0004` for arguments of the
wrong kind.
