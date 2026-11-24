- `urdr-xslt`: schema-aware XSLT. `xsl:import-schema` (with a location,
  inline, or the built-in `fn` schemas), the `validation` and `type`
  attributes on the instructions that build elements, attributes and
  documents, temporary trees that keep their types, `schema-element()`
  and typed patterns at priority 0.25, and typed modes (X-04).
- `urdr-xq-exec`: `urdr:validate($node, $mode)` validates a document,
  element or attribute node as XSLT does, and the `urdr:construction`
  pragma sets the construction mode for its body (X-04).
- `urdr-xml-validate`: `xsd::validate_constructed`, and attribute nodes
  validated on their own (X-04).
