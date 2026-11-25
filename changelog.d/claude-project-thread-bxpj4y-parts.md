- `urdr-catalog`, `urdr-engine`: a document of more than 16 MB is stored
  a batch of records at a time, with its path and value entries sorted
  in a bounded amount of memory; its full-text and range entries follow
  right after its transaction (`Catalog::index_pending`), read a part of
  the document at a time. Storing a 1 GB document peaks at about 3.9 GB
  with a 1 GiB page cache; before, it did not fit in memory.
- `urdr-catalog`: replacing or deleting a document of more than 16 MB
  reads it a part at a time to remove its entries, instead of whole.
- `urdr-index`, `urdr-fulltext`: full-text and range entries can be
  added and removed a part of a document at a time (`FullTextParts`,
  `RangeParts`); range keys are read in parts only when every step goes
  down from the node (`KeyEvaluator::reads_subtree_only`).
- `urdr-nodestore`: a partial read for many nodes at once
  (`NodeStore::read_partial`) no longer compares every record it keeps
  with every target, so reading 4,096 nodes' subtrees takes about 0.2 s
  instead of 4.6 s in a 94 MB document.
