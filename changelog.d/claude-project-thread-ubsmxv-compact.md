- `urdr-txn`: `Database::compact_into` copies a database, packed and
  without old versions, into fresh files that the next open swaps in,
  crash-safely, so the data file really shrinks (decision 75).
- `urdr-wal`: `Wal::file_names` and `Wal::remove_files` list and delete a
  log's files.
- `urdr-txn`: compacted records are stored settled, with a 1-byte header
  instead of 17 bytes, and behave like any old commit (decision 76).
