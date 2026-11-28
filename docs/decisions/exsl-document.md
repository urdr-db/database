# `exsl:document` is run as `xsl:result-document`

Taken on 28 Nov 2026, from the maintainer's answer on a decision card
(to build the extras that the remaining XSLT tests need).

- **Choice.** An `exsl:document` element (namespace
  `http://exslt.org/common`) in a sequence constructor, when that
  namespace is declared among the extension namespaces
  (`extension-element-prefixes`), is compiled as `xsl:result-document`.
  `element-available('exsl:document')` is true.
- **Why.** `exsl:document` is the `xsl:document` of the XSLT 1.1 draft,
  which became `xsl:result-document` in XSLT 2.0. Stylesheets written
  for XSLT 1.0 use it to write several output files, guarded by
  `element-available`; the DocBook stylesheets write their chunks with
  it and stop with "Can't make chunks" in a processor that has none of
  the instructions they know. With it they run unchanged
  (`docbook-001` of the XSLT 3.0 test suite).
- **Attributes.** They are those of `xsl:result-document` with the same
  meanings (`href`, `method`, `encoding`, `indent`, `doctype-public`,
  `doctype-system`, `media-type`, `omit-xml-declaration`, `standalone`,
  `cdata-section-elements`), and each is an attribute value template.
  `version` is the version of the output method, which
  `xsl:result-document` calls `output-version`. Any other attribute
  `xsl:result-document` has is accepted too; one it does not have is
  `XTSE0090`.
- **Rules.** Everything else is as for `xsl:result-document`: the
  result comes back as a result document of the transformation, two
  with one URI are `XTDE1490`, and in temporary output state it is
  `XTDE1480`. Its `xsl:fallback` children are not run.
- **What the Recommendation says.** Extension instructions are the
  processor's to offer (XSLT 3.0, section 24.2). This is the second
  thing Urdr offers from EXSLT, after the function `exsl:node-set`;
  the rest of EXSLT is not offered.
- Rejected: leaving it out, as before. The stylesheet falls through to
  its `xsl:message terminate="yes"`, which is correct and of no use to
  someone with a DocBook document.
