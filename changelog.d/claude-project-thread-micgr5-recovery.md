- `urdr-txn`, `urdr-bufmgr`: recovery no longer damages a B+tree page that
  was an undo page freed by garbage collection and allocated again by a
  split since the last checkpoint; each replay now forgets a page where the
  log frees it (P1-10).
