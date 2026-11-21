- `urdr-fulltext`, `urdr-catalog`: a full-text index built over documents
  already stored, such as one declared on a full collection, is written
  in one pass straight into packed shared records (`FullTextIndex::build`,
  decision `fulltext-shared-records`) instead of records per document and
  term, so the build writes far fewer records and the next compaction has
  nothing to pack.
