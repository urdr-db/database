- `urdr-xslt`: `fn:function-lookup` in the target expression of `xsl:evaluate` finds the
  XSLT functions (`document`, `key`, `system-property` and the rest), as it does in the
  other expressions of a stylesheet. Before, it found none, and calling the result was
  `XPTY0004`. Calling them by name there stays `XTDE3160` (decision
  `evaluate-function-lookup`, X-05).
- `urdr-xslt`: `key#2`, `key#3` and `current-output-uri#0` can be referenced and looked up
  like the other XSLT functions; `function-lookup` gave nothing for them before (X-05).
- `urdr-xq-exec`: `xpath:evaluate` takes a `function-lookup` option, a function of a name
  and an arity that `fn:function-lookup` in the expression asks when it finds no function
  itself (X-05).
