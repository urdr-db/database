- `urdr-xslt`: a copy keeps the base URI of its original (`xsl:copy`, `xsl:copy-of`,
  `fn:copy-of`, `fn:snapshot`, the built-in `shallow-copy` and `deep-copy` rules), and a
  shallow copy of a document keeps its unparsed entities; `xsl:copy` and the built-in copy
  rules make a new node from a text node or attribute where it is delivered as it is, and
  the built-in rules keep type annotations; a result tree has its URI as base URI (the base
  output URI, or the absolutized `href`), and results are told apart by that URI; a
  validated `xsl:result-document` raises its error where `xsl:try` catches it (X-05).
- `urdr-xq-exec`: a deep copy of a document or element (`copy … modify`, `transform with`,
  `validate`) keeps the base URI of the original; the pragma `urdr:copy-base-uri` gives a
  constructed element or document the base URI of the node it is a shallow copy of (X-05).
- `urdr-xml-parse`: `TreeBuilder::copied_base_uri` (X-05).
- `urdr-qt3-runner`: the XSLT runner resolves a source's `uri` against the test set and
  gives a test without an output file a base output URI (X-05).
