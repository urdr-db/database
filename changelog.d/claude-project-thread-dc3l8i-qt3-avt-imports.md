- `urdr-xslt`: an attribute value template makes its values into a
  string as simple content, so adjacent text nodes join without a space,
  and with XSLT 1.0 behaviour takes only the first item (X-05).
- `urdr-xslt`: `xsl:apply-imports` looks only at the template rules of
  modules imported into the stylesheet level of the current rule, not at
  those of a module imported beside it (X-05).
- `urdr-xslt`: a static variable keeps its compile-time value at run
  time when a variable of higher import precedence that is not static
  has the name of a static variable its expression used (X-05).
- `urdr-xslt`: `xsl:number` with a `format` that has no formatting token
  uses the whole string as prefix and as suffix (X-05).
- `urdr-xq-functions`: `fn:idref` takes each string of its argument as
  one ID and no longer splits it at whitespace (X-05).
