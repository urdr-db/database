- `urdr-xslt`: fix about 100 more XSLT 3.0 conformance tests (X-04): copies
  made by `xsl:copy-of` are new nodes, references to the XSLT functions and
  `function-lookup` work, simple content merges adjacent text, sort keys see
  the sorted item's focus, `lang` and `case-order` pick a collation, static
  declarations across imports follow import precedence, and engine errors
  map to the XSLT error codes.
- `urdr-xq-exec`: `$seq[$i]` with a numeric variable takes the item directly,
  so loops over positions are linear; copies of a document node keep its
  unparsed entities (X-04).
