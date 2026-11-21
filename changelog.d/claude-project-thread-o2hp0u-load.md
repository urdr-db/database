- `urdr-bufmgr`: compaction and backup copies build each tree page by page
  from keys in order with the new `btree::BulkLoad`, without logging, and
  checkpoint before the copy is used (decision `unlogged-copies`). The
  100 MB dictionary import with its compaction went from 52.7 s to 44.3 s,
  and the data on disk from 2.37 to 2.21 times the XML.
