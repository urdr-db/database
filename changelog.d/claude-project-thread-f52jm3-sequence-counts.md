- `urdr-xdm`: the storage of a sequence, a map and an array is held by
  counts of the thread that works with it (decision
  `values-per-thread`, step 5; follows P1-05). Measured on two TEI
  stylesheets, a transformation is about 2% faster on one thread and up
  to 9% faster on four. Results do not change.
