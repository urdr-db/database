- `urdr-xslt`: `xsl:merge-key` honours `lang` and `case-order` as
  `xsl:sort` does; keys index namespace nodes when their pattern can match
  one; a computed attribute name with the prefix `xmlns` and a
  `namespace` gets another prefix; static parameters are converted to
  their `as` type, with `XTDE0700` when none is supplied and the type
  needs one and `XTDE0050` when the default does not match (X-05).
- `urdr-xslt`: with XSLT 1.0 behaviour, attribute value templates,
  variable values and sort keys use the first item of a sequence (X-05).
- `urdr-xq-exec`: in XPath 1.0 compatibility mode, `to` takes the first
  item of each operand and `subsequence` converts its arguments to
  numbers (X-05).
- `urdr-xq-functions`: `round` and `round-half-to-even` with a precision
  round the exact value of a double or float (X-05).
- `urdr-qt3-runner`: the XSLT 3.0 runner gives stylesheets the
  environment's collections (X-05).
- `urdr-xslt`: an `xsl:result-document` format that no `xsl:output`
  declares is `XTDE1460` even when the result is not serialized, and
  statically when the format is fixed; a used package keeps its named
  output definitions for its own result documents (X-05).
- `urdr-xslt`: a template rule in `xsl:override` with `mode="#all"` is
  `XTSE3440`, and one that uses `xsl:apply-imports` is `XTSE3460` (X-05).
