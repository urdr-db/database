- `urdr-engine`: building deferred value indexes (`BuildValueIndexes`,
  `Session::build_value_indexes`, `\reindex`) now needs `manage` on the
  database, as compaction does, since every write to the database waits
  while it runs; `write` on one collection could stall the whole database
  before. Imports by users without it keep the index entry by entry
  (engine) or leave the build to the server's idle build (client, shell).
