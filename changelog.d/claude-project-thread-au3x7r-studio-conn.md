- `urdr-server`: serve Urðr Studio on a connection the HTTP API has already
  answered, so a reload no longer gets `urdr:HTTP0003 no such route` after
  the browser asked for another path such as `/` or `/.well-known/…`
  (ST-05).
