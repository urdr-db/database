- `urdr-fulltext`: a phrase decodes its smallest word's postings in
  full and each other word's only for the units the word before it has,
  skipping records without them and stepping over unwanted positions;
  `search_best_by` takes the caller's document order and reads the
  labels of only the `n` hits it returns, however many tie; and a unit's label
  is found without reading its whole document's units. In the 1 GB
  dictionary, phrase lookups take 45 ms at p99 instead of 59 ms, and
  `a i` 66 ms instead of 89 ms (performance lane after P1-33).
- `urdr-engine`: full-text hits for a query that needs only the best
  few are picked in document path order inside the index.
