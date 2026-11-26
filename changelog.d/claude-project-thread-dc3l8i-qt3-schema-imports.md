- `urdr-xslt`: of the `xsl:import-schema` declarations for one namespace only those with the
  highest import precedence are used; a schema document named twice is read once; a document
  at `schema-location` with another target namespace than the declaration's is `XTSE0220`;
  a host can know schemas by namespace (`ModuleLoader::schema_documents`), and then
  `schema-location` is not read (X-05).
- `urdr-xml-validate`: a schema location hint for a namespace the schema has is ignored
  instead of reported unsupported; values of types derived from `xs:ENTITY` are checked
  against the document's unparsed entities (X-05).
- `urdr-xml-serialize`: the adaptive method writes nodes with an XML declaration unless
  `omit-xml-declaration` is set, as the XML method does (X-05).
- `urdr-qt3-runner`: the XSLT runner reads expected results in their declared encoding,
  lets an initial match selection call `doc()`, knows the environment's schemas by
  namespace, and reads environment schemas with assertions (X-05).
