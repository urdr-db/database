- `urdr-catalog`: a bulk import now defers a collection's full-text and range
  indexes along with its value index, and builds them once at the end, the
  full-text index straight into packed records and each range index in key
  order; searches and lookups read the text meanwhile, with the same answers
  (decision `bulk-import`).
- `urdr-index`: `RangeIndex::build` builds a range index over many documents
  by sorting its entries first; declaring a range index on a full collection
  uses it.
- `urdr-bench`: `urdr-dictbench` reports where the load time goes and the
  peak memory of each step.
