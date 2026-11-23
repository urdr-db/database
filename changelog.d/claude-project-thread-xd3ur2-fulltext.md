- `urdr-fulltext-core`: new layer-2 crate with the storage-free part of full-text
  search (analyzers, definitions, unit reading, matching, BM25 ranking, snippets).
  `urdr-fulltext` re-exports it and keeps the inverted index. The query engine
  (`urdr-xq-exec`, `urdr-xq-functions`) now depends only on the new crate, so it
  builds without the storage engine, including for WebAssembly.
