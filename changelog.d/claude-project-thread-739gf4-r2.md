- `urdr-nodestore`: a document read from the store keeps the bytes of
  its chunks and reads names, text and attribute values from them when
  they are asked for, instead of building a record with its own strings
  for every node (decision `lazy-records`, performance review finding
  R2). `StoredDocument::records()` builds the records on first use.
  Indexed lookups are about half again as fast and a scan of a
  collection takes about a third less time; a decoded document takes
  about half the memory. The on-disk format does not change.
