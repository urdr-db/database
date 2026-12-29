- `urdr-engine`: an update query that would leave a stored document without
  exactly one root element, or with text beside it, fails with
  `urdr:DOC0001` and changes nothing (decision `one-root`). It used to save
  a document that no XML parser reads.
