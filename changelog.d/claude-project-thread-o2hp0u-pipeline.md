- `urdr-client`: imports keep two documents in flight, so the next one is
  sent and parsed while the server stores the last. `urdr-engine`: a
  document is parsed on the caller's thread before its job reaches the
  database thread, with `Catalog::store_events` (`urdr-catalog`) storing
  the parsed events. Storing the 100 MB dictionary with the value index
  deferred takes 6.0 s instead of 9.7 s.
