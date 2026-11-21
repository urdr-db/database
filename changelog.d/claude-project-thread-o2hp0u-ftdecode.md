- `urdr-fulltext`: a full-text build decodes documents and finds their units on
  its helper threads too, through the shared build pipeline
  (`urdr_index::pipeline`), so the database's thread only reads each
  document as stored and merges the results (decision `parallel-builds`).
  `FullTextBuild::add` takes a `BuildDoc` (performance lane after P1-33).
