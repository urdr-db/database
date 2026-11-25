- `urdr-xslt`: accumulators apply only to the trees XSLT 3.0 section
  18.2.2 names: the initial match selection takes the initial mode's
  `use-accumulators` (none without an `xsl:mode` declaration), and so do
  the documents `xsl:source-document` and `xsl:merge-source` read. Every
  accumulator applies to other trees. `accumulator-before` and
  `accumulator-after` on a tree the accumulator does not apply to raise
  `XTDE3362`. `urdr-xq-exec`: the new functions `urdr:use-accumulators`
  and `urdr:accumulator-applicable` keep the marks (X-05).
