- `urdr-nodestore`, `urdr-index`, `urdr-catalog`: an update query writes
  only the parts of a document it changed, and only the index entries the
  change touches, instead of storing the document again (U-08, #633,
  decision `partial-writes`).
- `urdr-bufmgr`, `urdr-txn`: `BTree::before` and `VTree::before` find the
  last record before a key.
- `urdr-xq-update`: checking that a query changes no node twice no longer
  takes time that grows with the square of the number of changes; a change
  to all 133,000 entries of a document took 45 s, now 4 s (#633).
