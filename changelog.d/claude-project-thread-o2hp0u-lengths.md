- `urdr-fulltext`: every posting carries its unit's number of words
  (layout version 3; older indexes are rebuilt when the database opens),
  so searches rank hits from the postings and read labels only for the
  hits they return. New `FullTextIndex::search_best` gives the best `n`
  with every hit tied with the last; the engine uses it to read only the
  hits a query can use. Phrase lookups in the 1 GB dictionary: 52 ms at
  p99 instead of 105 ms (decision `fulltext-unit-lengths`; performance
  lane after P1-33).
