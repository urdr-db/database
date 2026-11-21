- `urdr-bufmgr`: a checkpoint writes neighbouring dirty pages together, up
  to 32 in one write (`StorageBackend::write_pages`), with up to 8 writes in
  flight, instead of one page at a time. At 100 MB in `urdr-compare`, the
  compaction after an import drops from about 5 to 2.2 s and the value
  index build from about 9.5 to 7 s.
- `urdr-storage-page`: only one change of the data file's length is in
  flight at a time. Two writes that grew the file at once could have
  their `set_len` calls land out of order, and the shorter one cut off
  pages the other had just written.
