- `urdr-fulltext`: a search builds the label and reads the length of only
  the units it matched, not of every unit in each document with a match.
  Phrases of very common words, which match in hundreds of documents, are
  found in half the time: over the 100 MB dictionary benchmark, the search
  for "u a" takes about 29 ms instead of 61 ms, and the whole phrase
  lookup about 143 ms instead of 175 ms.
