- `urdr-xml-validate`: `is-id` and `is-idrefs` follow the typed value, so a
  list of `xs:ID` holding two values is no ID and a union's `xs:IDREF`
  member counts; `xsd::builtin_schema` gives the schema of no schema
  documents, with the `xsi:` attributes, which `validate lax` and
  `validate type` use when no schema is in scope (SA-06).
