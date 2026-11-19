- `urdr-bufmgr`: page splits are logged as one `BTREE_SPLIT` record describing the cut,
  with only the new page's bytes, and pages are cut near the end when keys arrive in
  order, so they stay 90% full (decision 66).
- `urdr-wal`: records leave out runs of 64 or more zero bytes (flag bit 0), mostly the
  empty middle of page images. Together these cut the log of a 10 MB dictionary load
  from 875 MB to 404 MB.
