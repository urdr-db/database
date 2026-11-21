- `urdr-engine`: a top-N lookup such as the 50 first lemmas of a prefix in
  Czech order reads only the first 50 hits it can order and the few it
  cannot (a value longer than the index keeps, a wrapper element's
  candidates). One such hit used to make it read and sort every hit's
  document (performance lane after P1-33).
