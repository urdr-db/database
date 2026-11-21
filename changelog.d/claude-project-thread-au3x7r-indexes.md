- `urdr-protocol`: `ListIndexes` lists each collection's value index state and
  full-text indexes with their definitions, answered by `IndexList` frames
  (decision `list-indexes`, ST-06).
- `urdr-engine`: `Session::indexes` and `FullTextSpec::from_def` (ST-06).
- `urdr-server`: serve `ListIndexes` (ST-06).
- `urdr-client`: `Client::list_indexes`; the shell lists indexes with
  `\indexes DB [COLLECTION]` (ST-06).
- `@urdr/client`: `listIndexes(database, collection?)` (ST-06).
