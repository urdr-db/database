- `urdr-engine`: a query that wants the first few full-text hits passing
  a filter, `(ft:search(...)[P])[position() le N]`, reads only the
  documents of the best few hits first, and every hit only if too few of
  those pass (decision `best-hits-first`). Answers do not change. Over
  the 100 MB dictionary benchmark the phrase lookup for "u a" takes about
  34 ms instead of 134 ms, and the phrase p99 is about 33 ms.
- `urdr-xq-exec`: `[position() le N]` and `[position() lt N]` stop
  pulling their input after the `N`-th item, as `[N]` already did; items
  after it are not evaluated. Hosts learn through
  `IndexResults::fulltext_ran_out` when a query used every full-text hit
  they gave.
