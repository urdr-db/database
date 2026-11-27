- `urdr-nodestore`: storing a document builds its records as a handler of
  `Parser::read` over the bytes in memory, with borrowed tags and text,
  instead of from owned events. Labels are built without a temporary
  buffer and a text node's characters take one exact allocation: about
  61 to 105 MB/s on XMark, and storing the whole document goes from
  about 11.1 to 9.5 s.
  `urdr-xml-parse`: `XmlError::new` is public, so a handler can stop
  reading with an error of its own.
