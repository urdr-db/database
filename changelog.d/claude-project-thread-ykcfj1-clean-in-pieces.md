- `urdr-engine`, `urdr-txn`: old versions of changed records are collected
  a piece at a time between requests, not all at once at a checkpoint.
  After a backup beside heavy saving, collecting them had blocked every
  request of that database for 111 seconds in a test. A backup beside heavy
  saving also gets about a fifth of the database's time now, not just 2 ms
  between other requests (decision `copy-in-pieces`).
