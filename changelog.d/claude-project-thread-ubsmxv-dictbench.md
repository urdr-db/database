- `urdr-bench`: add `urdr-dictbench`, the dictionary workload of `docs/benchmarks.md`
  (bulk load with indexes, exact and prefix lemma lookups, undeclared path lookups),
  run nightly at 100 MB and weekly at 1 GB (P1-12, P1-14).
- `urdr-index`: `RangeIndex::first` returns the first nodes in index order, reading
  only as much of the index as it needs (P1-14).
- `urdr-txn`: `VTree::range_limit` reads the first records of a key range (P1-10).
