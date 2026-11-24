- `urdr-bufmgr`: read ahead the B+tree pages a batch of keys leads to, 16
  reads at a time (`BufferManager::prefetch`, `BTree::prefetch`). The
  value, range and full-text indexes use it before writing a document's
  entries, so storing one document into a large database no longer waits
  for thousands of index pages one read after another.
- `urdr-bench`: the dictionary benchmark defers the value index during the
  load as `urdr import` does, and times storing 8 more files one at a time
  into the loaded database ("store one more file").
