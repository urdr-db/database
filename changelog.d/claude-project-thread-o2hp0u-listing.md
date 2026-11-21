- `urdr-engine`: a lookup in a collection no longer lists every document
  of the collection first. Each database keeps its collection lists from
  query to query until the next commit, so exact lemma lookups in the
  1 GB dictionary take 0.9 ms at p99 instead of 9.4 ms (performance lane
  after P1-33).
