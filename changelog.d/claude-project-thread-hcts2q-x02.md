- `urdr-xslt`: run stylesheets on the shared query engine: `transform`
  turns a stylesheet into an XQuery module (templates and modes become
  functions) and evaluates it. Covers template rules with priorities and
  import precedence, modes and `on-no-match`, `apply-templates`,
  `call-template`, `next-match` and `apply-imports` (also from named
  templates), parameters including tunnel parameters, `for-each` and
  sorting, `for-each-group`, `xsl:key` and `key()`, attribute sets,
  `xsl:number`, `xsl:iterate`, `xsl:analyze-string`, `xsl:try`, maps,
  `xsl:result-document`, `document()`, `copy-of()` and the XSLT type error
  codes; `parse_source` applies `xsl:strip-space` and
  `xsl:preserve-space` while reading source documents (X-02).
- `urdr-qt3-runner`: the XSLT 3.0 runner runs transformations and grades
  their results, with a 30-second limit per test (X-02).
