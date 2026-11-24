- `urdr-engine`: a stylesheet sent as text with no database or path can
  read stored documents with `doc('/database/path')` (its base URI is now
  `urdr:/`) instead of failing with `err:FODC0005` (X-03).
- `urdr-xml-serialize`: a stored document written in another encoding,
  such as ISO-8859-1, comes back with `encoding="UTF-8"` in its XML
  declaration, matching the UTF-8 bytes, so re-parsing it keeps accented
  letters. Stylesheet modules stored that way now run correctly too.
