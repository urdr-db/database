- `urdr-storage-page`: `PageStore::trim` shortens the data file to the
  pages in use, and compaction calls it on the copy, so a compacted
  database keeps no room reserved ahead (P1-10).
- `urdr-wal`: new databases use 16 MiB log segments instead of 64 MiB, so
  the log takes 16 MiB at rest (P1-10).
