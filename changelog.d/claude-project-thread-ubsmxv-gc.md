- `urdr-txn`: collect garbage at every checkpoint: free undo pages no
  snapshot in use can need and remove deleted records for good, so the
  data file stops growing under updates (P1-10).
- `urdr-txn`: snapshots are now registered while they live, so
  `Snapshot` is `Clone` instead of `Copy`; drop it when a read ends
  (P1-10).
