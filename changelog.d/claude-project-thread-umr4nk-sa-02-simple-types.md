- `urdr-xml-validate`: user-defined simple types: restrictions with
  every facet but `xs:assertion`, lists and unions, checked against their
  base types when a schema loads and applied to values when a document
  is validated; IDs and IDREFs inside lists and unions count (SA-02).
- `urdr-xsd-types`: `restriction` module with the constraining facets and
  XML Schema's equality and order of values (SA-02).
- `urdr-xsd-regex`: `Regex::xsd` compiles patterns in XML Schema's own
  dialect; the surrogate blocks match nothing instead of failing to
  compile (SA-02).
