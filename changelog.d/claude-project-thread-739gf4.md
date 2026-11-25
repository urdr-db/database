- `urdr-engine`: stored documents are decoded on the thread that asked for
  them, not on their database's thread, which now only fetches their
  chunks, about 256 KiB per job (decision `caller-thread-decode`,
  performance review finding R3). On the 100 MB dictionary, four clients
  get 8,000 indexed lookups a second where they got 3,300, and a lookup
  beside a scan of the collection waits at most 21 ms, not 2 seconds. A
  compaction waits for reads that are between two batches.
- `urdr-nodestore`: `NodeStore::read_partial_encoded` reads the chunks a
  partial read needs without decoding them, and `EncodedPartial::decode`
  decodes them on any thread; `NodeStore::read_next_bytes` and
  `EncodedDocument::append` fetch a big document in pieces;
  `NodeStore::name_table` keeps the table until a name is added.
- `urdr-bench`: `urdr-readbench` measures reads through the engine by one
  and by several clients, and lookups beside a collection scan
  (`docs/testing/benchmarks.md`).
