- `urdr-catalog`: a bulk import now defers a collection's full-text and range
  indexes along with its value index, and builds them once at the end, the
  full-text index straight into packed records and each range index sorted
  and written in place; searches and lookups read the text meanwhile, with
  the same answers (decision `bulk-import`). The 1 GB dictionary loads in
  216 s instead of 1,651 s on a 4-core machine, with a peak of 1.4 GB.
- `urdr-index`: `RangeIndex::build` builds a range index over many documents,
  computing keys on helper threads when the evaluator allows it
  (`KeyEvaluator::for_threads`) and writing the sorted entries in place
  (`RangeWriter::rebuild`); declaring a range index on a full collection
  uses it.
- `urdr-bench`: `urdr-dictbench` reports where the load time goes and the
  peak memory of each step, and gives the compaction copy the server's cache.
