- `urdr-bufmgr`: add a B+tree on the buffer manager: optimistic walks that
  restart on change, splits up to the root, freeing of empty leaves, and
  WAL logging with full page images and crash recovery (P0-18b).
- `urdr-bufmgr`: add page pins and `try_fix_exclusive`, so a change can
  latch several pages without waiting while it holds a latch (P0-18b).
