- `urdr-engine`, `urdr-client`, `urdr-shell`: imports of 16 MB of XML or
  more store their documents without value index entries and build the
  index in one step at the end (decision `bulk-import`); `urdr import
  --no-bulk` keeps it on, and `\reindex DB COLLECTION` builds what an
  import cut short left off. A database idle for five minutes builds it
  too.
- `urdr-protocol`: `DeferValueIndex` and `BuildValueIndexes` requests
  (frames 83 and 84), also in the TypeScript client.
