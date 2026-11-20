- `urdr-fulltext`: the full-text index: units picked by path, words that
  break at every element except listed inline ones (TEI `hi`, `expan` and
  similar by default), one reading of each TEI `choice`, positions for
  phrases, prefix search, `AND`/`OR`/`NOT`, BM25 ranking and snippets, in
  versioned B+trees updated with the documents (decisions
  `fulltext-inline-elements`, `fulltext-default-inline` and
  `fulltext-choice-readings`, FT-02).
- `urdr-catalog`: declare, drop and list full-text indexes per collection;
  they are kept up to date on every store and delete and rebuilt when the
  analyzer or fold version changes (FT-02).
