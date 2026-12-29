- `urdr-catalog`, `urdr-engine`, `urdr-protocol`, `urdr-server`,
  `urdr-client`, `urdr-shell`: `urdr check DB` and `\check DB` compare every
  index of a database with its documents and list what does not match,
  beside other work and without changing anything (protocol 1.21,
  `CheckIndexes`; decision `index-check`, U-09, #633). The TypeScript client
  has `checkIndexes`.
- `urdr-catalog`: a full-text or range index declared just after a document
  of more than 16 MB was stored no longer gets that document's entries
  twice, and none stay behind when the document is deleted.
