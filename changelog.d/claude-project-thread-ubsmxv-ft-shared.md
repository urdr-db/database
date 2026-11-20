- `urdr-fulltext`: pack each word's postings of many documents into shared
  records before compacting, which takes the full-text index from 0.80× to
  0.35× the XML in the dictionary benchmark; `urdr-catalog` gains
  `pack_fulltext`, and the engine runs it before every compaction
  (decision `fulltext-shared-records`, FT-02).
