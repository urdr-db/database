- `urdr-bufmgr`: a B+tree scan copies entries out of a leaf only up to its
  end key and in growing batches, and `VTree::range` keeps the copies
  instead of copying each key and value twice more. At 100 MB in
  `urdr-compare`, prefix lookups with many hits are about 10% faster and
  exact and fetch medians about 12% faster.
