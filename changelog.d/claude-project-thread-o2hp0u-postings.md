- `urdr-fulltext`: searches read each word's postings into flat lists
  instead of a list per unit, and match a phrase by walking its rarest
  word and seeking the others to the same unit. Phrase lookups in the
  1 GB dictionary take 105 ms at p99 instead of 264 ms (performance lane
  after P1-33).
