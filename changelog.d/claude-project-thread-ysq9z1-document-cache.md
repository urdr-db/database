- `urdr-engine`, `urdr-server`: the documents the last requests read whole are kept as trees
  between requests, up to 256 MiB for all databases together (`--document-cache`,
  `[storage] document_cache`, `OpenOptions::document_cache_bytes`; 0 keeps none). A query or
  a transformation of the same content, known by its database and content ID, no longer
  fetches and decodes it again. Permissions are checked on every request as before, and
  nothing read in an open transaction is kept (decision `document-cache`, X-02).
- `urdr-nodestore`: `StoredDocument::again` gives a read document as another tree, with an
  identity of its own, without reading or copying it: what was read is shared between the
  two (X-02).
