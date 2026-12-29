- `urdr-fulltext`, `urdr-catalog`: an update query changes only the
  full-text entries of the units it touches, also when it adds or deletes
  units (U-11, #633, decision `unit-numbers`). Adding an entry to a 20 MB
  document with a full-text index takes about 5 ms, where it took 4 s.
  Full-text indexes are rebuilt once when a database is first opened.
