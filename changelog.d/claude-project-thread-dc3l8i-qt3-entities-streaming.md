- `urdr-xslt`: `system-property('xsl:supports-streaming')` answers `yes`
  (X-05).
- `urdr-xslt`: a document parsed as input to a transformation leaves out
  whitespace-only text in elements its DTD declares with element
  content, unless `xml:space="preserve"` is in force; stored documents
  and documents a query reads keep it (decision
  `source-element-content`, X-05).
- `urdr-xslt`: `xsl:include` and `xsl:import` can name a stylesheet
  embedded in a document (`href="doc.xml#id"`), and an element of a
  stylesheet written in an external entity has the entity's location as
  its base URI (X-05).
- `urdr-xslt`: a static expression can refer to
  `available-system-properties#0`, and a global variable's expression
  sees the base URI of its own module in `static-base-uri()` (X-05).
- `urdr-xml-parse`: an element written in an external entity has the
  entity's location as its base URI in an in-memory tree
  (`Parser::entity_location`, `TreeBuilder::event_of`); new
  `declared_encoding` (X-05).
- `urdr-engine`: `fn:unparsed-text` reads a file that starts with an XML
  declaration in the encoding it declares when the call names none
  (X-05).
- `urdr-xslt`: the values of an accumulator are found in one visit per
  tree and kept, instead of one walk from the root per call (a 200 KB
  document with a thousand calls: 75 s before, 0.2 s now);
  `accumulator-before` and `accumulator-after` without a context item
  are `XTDE3350`, and a value of the wrong type is `XPTY0004` (X-05).
- `urdr-xslt`: an attribute set sees the focus of the instruction that
  uses it (`position()`, `last()`), and keeps the caller's current mode
  and current template rule for `mode="#current"`, `xsl:next-match` and
  `xsl:apply-imports` (X-05).
- `urdr-xslt`: `xsl:merge` merges snapshots for a source declared
  streamable, reports an unsorted input (`XTDE2220`) at the group that
  reaches it, and takes only strings in `for-each-source`; `fn:snapshot`
  keeps the type annotation of the node (X-05).
- `urdr-xslt`: an error in a predicate of a pattern means no match; a
  pattern has no captured substrings (`regex-group()` is empty there);
  `element-available` with an unprefixed name uses the default namespace
  in scope (X-05).
- `urdr-xslt`: `xsl:catch` can name the XSLT codes of errors the engine
  raises in its own terms (`XTDE0420`, `XTDE0430`, `XTDE0440`,
  `XTDE0450`, `XTDE0640`, `XTDE1030`) (X-05).
- `urdr-xslt`: decimal formats and namespace aliases are local to their
  package; two attributes of a literal result element that an alias
  gives the same name are `XTSE0813`; attribute sets that use each other
  in a circle across packages are `XTDE0640`; an overriding component
  may differ from the overridden one in union types with the same
  members, and a used package's schema imports join the using
  package's (X-05).
- `urdr-xslt`: `fn:stream-available` is also true for a resource that is
  XML as far as its first start tag; `xsl:source-document` with an
  `href` that is not a URI is `FODC0005`; `document()` and
  `xsl:source-document` take fragment identifiers; a static expression
  can read the stylesheet's own modules with `doc()`; a streamable
  attribute set that uses one that is not is `XTSE0730`; `xsl:evaluate`
  honours `schema-aware`; `fn:transform` runs the streamability analysis
  when the call asks for a processor that supports streaming (X-05).
- `urdr-xq-functions`: new `urdr:xml-starts($text)`, also in the
  TypeScript client's function list; `fn:resolve-uri` accepts spaces and
  keeps them (X-05).
- `urdr-xq-exec`: `xpath:evaluate` takes the boolean option
  `schema-aware` (X-05).
- `urdr-xml-parse`: a processing instruction at the top of an external
  entity has the entity's location as its base URI (X-05).
- `urdr-qt3-runner`: `assert-type` in the XSLT runner checks the result
  as delivered (a document node unless the test asks for a raw result);
  a source streamed into a streamable initial mode is the initial match
  selection only (X-05).
