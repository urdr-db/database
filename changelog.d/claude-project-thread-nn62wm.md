- `urdr-catalog`: the index build after a bulk import reads and decodes
  each document once and fills the value index, the full-text indexes and
  the range indexes from that one pass, with one shared memory budget of
  64 MiB (decision `bulk-import`). It starts only when nothing else uses
  the database and, before it turns the indexes on, checks that no document
  was stored, replaced or deleted in the collections it built; if one was,
  it fails as busy and the indexes stay deferred until the next build. The
  1 GB dictionary loads in 152 s instead of 186 s on a 4-core machine (its
  index build takes 81 s instead of 114 s), with the same peak memory.
- `urdr-txn`: `Database::check_idle` tells whether a transaction, a
  snapshot, a rebuild or a backup uses the database, for builds that commit
  before they rebuild a tree.
- `urdr-index`: `RangeIndex::rebuild` builds several range indexes from one
  sort (`RangeRebuild`), `RangeKeys` computes one document's keys on any
  thread, and `ValueIndex::rebuild_later` with `ValueRebuild::push` takes
  entries computed elsewhere (`DocValues`); `RangeWriter::rebuild` is gone.
- `urdr-fulltext`: `FullTextReader` reads one document's words on any
  thread and `FullTextBuild::add_words` takes them.
