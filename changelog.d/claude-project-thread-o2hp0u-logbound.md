- `urdr-txn`: a transaction that writes a lot no longer keeps its whole
  write-ahead log in memory until it commits: a write, and each step of
  an abort, makes the log durable once more than two segments of it
  wait (32 MiB by default). Building the full-text index of the 1 GB
  dictionary held about 0.8 GB of log on top of the page cache
  (performance lane after P1-33).
