- `urdr-txn`: `VTree::rebuild` replaces everything in a versioned tree by
  records pushed in key order, written page by page and swapped in under
  the tree's root in one logged step, with transactions held off
  meanwhile (decision `bulk-import`). `urdr-bufmgr` adds `BTree::pages`
  and `BTree::replace_with` for it. The first step of the bulk import
  mode.
