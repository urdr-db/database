- `urdr-fulltext`: build full-text indexes on several threads (decision
  `parallel-builds`). The database's thread reads each stored document while
  helper threads cut earlier ones into words and group them by term; it
  merges their results in document order, a fixed number of documents
  later, so the index and every disk operation are the same whatever the
  number of threads. `FullTextBuild::add` now takes the document as an
  `Arc<StoredDocument>`, and `FullTextBuild::threads` sets how many threads
  a build uses (by default as many as the machine runs at once, up to 8).
  On the 100 MB dictionary benchmark the full-text step of a load drops
  from about 7.7 s to 5.5 s on 4 cores (performance lane after P1-33).
