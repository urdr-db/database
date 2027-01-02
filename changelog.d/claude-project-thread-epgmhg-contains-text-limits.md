- `urdr-fulltext-core`, `urdr-xq-exec`: `contains text` keeps the query's memory and time limits while
  it matches. Before, one short query could take far more memory than its limit allows, enough to stop
  the server, or run on long after its time was up (security review finding H5, FT-06).
- `urdr-xq-exec`: `contains text` on an element with many child elements no longer looks at all of them
  again for each one: 40,000 children took 10 seconds and now take a small part of one.
- `urdr-fulltext-core`: `using stemming` leaves words of more than 1,000 bytes as they are.
