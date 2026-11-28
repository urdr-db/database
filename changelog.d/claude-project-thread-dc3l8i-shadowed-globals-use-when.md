- `urdr-xslt`: a global variable whose declaration binds a variable of its own name, as in
  `<xsl:variable name="i" select="for $i in 1 to 3 return $i * 2"/>` or with a local
  `xsl:variable` inside its content, is no longer refused with `XPST0008`, and such a name
  no longer makes a false `XTDE0640` circle between two global variables (X-05).
- `urdr-xslt`: a top-level element in no namespace that `xsl:use-when` switches off is
  dropped; it was `XTSE0130` (X-05).
