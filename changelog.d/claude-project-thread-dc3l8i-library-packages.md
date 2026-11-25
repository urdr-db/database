- `urdr-xslt`: more XSLT 3.0 conformance (X-05). The built-in template
  rules apply templates to the members of an array; `group-starting-with`
  and `group-ending-with` patterns see local variables named `$p`;
  `xsl:strip-space` and `xsl:preserve-space` need declared prefixes
  (`XTSE0280`); the global variables of a used package have no context
  item, and one that requires it is `XTTE0590`; an overridden required
  parameter is no longer required; `fn:function-lookup` in a used
  package finds that package's own functions; `function-available` finds
  stylesheet functions and the functions XSLT adds.
- `urdr-xq-exec`: in XPath 1.0 compatibility mode an empty argument where
  a number is expected is `NaN`, so `round(())` is `NaN`; a namespace
  node that binds the prefix namespace fixup chose for an element's name
  makes that binding the element's own, so a later conflicting one is
  `XQDY0102`.
