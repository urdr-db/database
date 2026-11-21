- `urdr-xslt`: serialize transformation results with their output
  definitions: `transform` returns serialization parameters for the
  principal result and each `xsl:result-document`, built from
  `xsl:output` declarations (named and unnamed, by import precedence),
  `xsl:character-map` and the attributes of `xsl:result-document`. The
  method defaults to `html` for an `html` root element, and `build-tree`
  decides whether a result becomes a document node; a map in a result
  tree is `SENR0001` (X-02).
- `urdr-qt3-runner`: the XSLT 3.0 runner grades serialization assertions
  with the transformation's own output settings (X-02).
