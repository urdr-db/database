- `urdr-txn`, `urdr-bufmgr`: `VTree::put_sorted` and `BTree::put_sorted`
  write a sorted batch one leaf at a time, and undo records a page at a
  time, with the same log records and formats as a loop of `put`. The
  value index writes its entries this way: loading XMark at scale 1 takes
  8.8 s instead of 10.5 s (P1-14b).
