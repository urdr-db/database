- `urdr-fulltext`: build full-text indexes with less work per word. Words go
  straight from the text into the build's term lists, with no token, string
  or per-document map made for each word; plain Latin text is cut into words
  by a fast path that gives the same words as the full Unicode rules; the
  build's maps use a faster hash. On the 100 MB dictionary benchmark the
  full-text step of a load drops from about 8.1 s to 7.1 s (performance lane
  after P1-33).
