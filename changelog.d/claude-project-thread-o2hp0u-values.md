- `urdr-index`: `ValueIndex::rebuild` builds the value index again from
  the documents: entries are sorted, in run files next to the database
  when they outgrow 64 MiB, then written page by page and swapped in
  (decision `bulk-import`). `finish_keeping` keeps the entries of
  documents that were not rebuilt. The catalog uses it when the fold or
  the entry layout changes: 14.5 s instead of 33 s for 100 MB of
  dictionary XML. `urdr-txn` adds `Database::fs`.
