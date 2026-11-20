- `urdr-engine`: an index lookup over `fn:collection` or `fn:doc` reads
  only the found nodes' subtrees and ancestors, not their whole
  documents, when the query provably looks only inside them (decision
  `partial-reads`). At 100 MB, `path` lookups drop from about 10 to
  4.5 ms at p99 and `fetch` from 9.7 to 4.0 ms.
