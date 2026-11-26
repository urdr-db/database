- `urdr-xslt`: `item-separator="#absent"` on `xsl:output` and `xsl:result-document` sets no
  item separator, and on `xsl:result-document` it takes away the one of the output
  definition (XSLT 3.0, sections 25.1 and 26). It was taken for the separator itself. The
  XSLT 3.0 suite passes 11,794 of 11,840 applicable tests (X-05).
