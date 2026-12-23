- `urdr-engine`, `urdr-bufmgr`, `urdr-txn`, `urdr-io`, `urdr-storage-api`,
  `urdr-storage-page`: requests go on while a checkpoint is written. Beside
  three clients saving 171 KB documents without a break into a 1 GB
  database, every request waited 0.8 s for each one, every two seconds. That
  pause is gone, and such clients save about 30% more documents. A restart
  after a crash can take longer, because up to 768 MB of log are read
  instead of 256 MB (decision `checkpoints-beside-jobs`).
- `urdr-engine`: a compaction that cannot follow the changes made meanwhile
  slows them down until it has ended.
