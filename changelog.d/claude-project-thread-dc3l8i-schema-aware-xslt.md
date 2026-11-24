- `urdr-xslt`: schema-aware XSLT. `xsl:import-schema` (with a location,
  inline, or the built-in `fn` schemas), the `validation` and `type`
  attributes on the instructions that build elements, attributes and
  documents and on `xsl:source-document` and `xsl:merge-source`,
  temporary trees that keep their types, `schema-element()` and typed
  patterns at priority 0.25, `schema-attribute()` patterns, typed modes
  (with `typed="strict"` and `"lax"` reading element names as
  `schema-element()`), `input-type-annotations="strip"`, casts to QName
  and NOTATION schema types with the stylesheet's namespaces, and the
  XSLT error codes of validation (X-04).
- `urdr-xq-exec`: `urdr:validate($node, $mode)` validates a document,
  element or attribute node as XSLT does, the `urdr:construction` pragma
  sets the construction mode for its body, and the `urdr:namespaces`
  pragma adds statically known namespaces (X-04).
- `urdr-xml-validate`: `xsd::validate_constructed`, attribute nodes
  validated on their own, and `Schema::is_namespace_sensitive` (X-04).
- `urdr-xdm`: `strip_type_annotations`, an untyped view of a tree (X-04).
- `urdr-xsd-types`: an `xs:NOTATION` value casts to `xs:QName` (X-04).
