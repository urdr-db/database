- `urdr-index`: rebuild the value index on several threads (decision
  `parallel-builds`). Helper threads decode each document, find its nodes'
  paths in a copy of the path summary (`PathIndex::table`, `PathTable`) and
  compute its entries, which go to the sort in document order a fixed number
  of documents later; the sort sorts each buffer on several threads. The disk
  sees the same operations whatever the number of threads.
  `ValueRebuild::add` takes a `BuildDoc` (a decoded document, or one as
  stored with its name table), and `urdr_index::pipeline::Pipeline` offers
  the scheme to other builds (performance lane after P1-33).
