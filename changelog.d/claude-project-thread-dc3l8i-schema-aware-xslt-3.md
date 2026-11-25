- `urdr-xslt`: `xsl:result-document` validates its result tree
  (`validation` and `type`), `xsl:copy` validates its copy, and
  `xsl:copy-of validation="strip"` makes untyped copies inside temporary
  trees. Copies keep `is-id` and `is-idrefs` under `strip`, `fn:copy-of`
  keeps types, `preserve` raises `XTTE0950` for copies that lose the
  namespaces of their QName content, and a bad `xsi:type` is `XTTE1510`
  under `lax`. `type-available` knows `xs:anyType`, `xs:anySimpleType`,
  `xs:untyped`, the built-in list types and the imported schema's types.
  A pattern whose test raises an error does not match, and `namespace::*`
  matches a parentless namespace node (X-04).
- `urdr-xq-plan`: `LowerOptions::strip_keeps_ids`, for hosts whose copies
  under `construction strip` keep their ID properties (X-04).
- `urdr-xq-exec`: `element(*, U)` and `attribute(*, U)` with a pure union
  type `U` match nodes of its member types, and the copies of XQuery
  Update's `copy $v := ...` keep their types under `construction
  preserve` (X-04). `urdr:validate` validates an element with `xsi:type`
  strictly without a declaration of it.
- `urdr-xml-validate`: `xsi:type` may name `xs:NMTOKENS`, `xs:IDREFS` and
  `xs:ENTITIES` (X-04).
