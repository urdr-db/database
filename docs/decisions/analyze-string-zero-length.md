# `xsl:analyze-string` runs on `urdr:analyze-string`

Taken on 24 Nov 2026 by Martin, for work package X-04.

XSLT 3.0 lets `xsl:analyze-string` use a regular expression that matches
an empty string, such as `^[\t ]*$` for an empty line. XPath 3.1's
`fn:analyze-string` must reject such an expression (`FORX0003`), so the
shared engine offers a second, public function in `urn:urdr`:

- `urdr:analyze-string($input as xs:string?, $regex as xs:string,
  $flags as xs:string) as element(fn:analyze-string-result)`, with a
  two-argument form, gives what `fn:analyze-string` gives, except that a
  zero-length match is allowed and becomes an empty `fn:match` element,
  as in XPath 4.0. A zero-length match that starts where the previous
  match ended is not reported.

`urdr-xslt` turns `xsl:analyze-string` into a call to it, so the XSLT 2.0
error `XTDE1150` is no longer raised.

The alternative was to leave these stylesheets failing until XPath 4.0
support arrives. The public function follows decision
`unparsed-entity-functions` and is useful to queries as well.
