- `urdr-engine`: every document and binary resource has an opaque version, and stores and deletes may require
  the version they read, failing with the new `urdr:RES0004` if someone changed the document meanwhile
  (decision `conditional-store`). Ratatoskr 1.1 carries it as `expected_version`, `ResourceDone.version` and
  `ResourceEntry.version`; the HTTP API as `ETag`, `If-Match` and `If-None-Match: *`, answering `412`; the Rust
  and TypeScript clients as `store_document_if` / `expectedVersion`, `retrieve_document_versioned` /
  `retrieveDocumentVersioned` and `delete_document_if`; the shell as `\store DB PATH FILE VERSION` and
  `\delete DB PATH VERSION`, with versions shown by `\ls`. Stores now return the new version.
