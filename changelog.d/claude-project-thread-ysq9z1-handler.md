- `urdr-xml-parse`: `Parser::read` hands a document to a `Handler` piece by piece, without an
  owned event for every text and tag; `TreeBuilder` is one, and `parse_tree` and
  `parse_document` read with it. With the names met last kept at hand, reading a 20 MB
  document into a tree takes a quarter fewer instructions (X-02).
- `urdr-xml-parse`: a tree's table of nodes makes room once for the rest of its document
  (`TreeBuilder::progress`) or for a known number of nodes (`TreeBuilder::reserve`) instead
  of doubling: the tree of a 20 MB document takes 180 MB instead of 276 (X-02).
- `urdr-xslt`: source documents are read with a handler. Whitespace before, in and after an
  entity reference is one text, and is stripped only when all of it is whitespace: `x&s;`
  with an entity of one space lost that space in an element named by `xsl:strip-space`
  (X-02).
