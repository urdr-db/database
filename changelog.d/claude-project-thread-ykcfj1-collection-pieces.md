- `urdr-engine`, `urdr-xq-exec`: a query that has to read a whole
  collection reads one document at a time and lets go of each before the
  next, instead of holding the collection in memory until it ends. It
  gives the same answer; collections larger than the query memory limit
  can now be queried. Compaction waits for such queries (decision
  `collection-pieces`).
