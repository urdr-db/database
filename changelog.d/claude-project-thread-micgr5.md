- `urdr-xml-parse`: a `Handler` gets borrowed start tags and names
  (`StartTag`, `NameRef`, `AttributeRef`), and the parser keeps open
  element names in one buffer, so reading with `Parser::read` allocates
  nothing per element; about 15% faster on XMark.
