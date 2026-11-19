- `urdr-index`: add the automatic path-value index with exact keys; every
  element and attribute is indexed by its value, cut to 200 bytes, with
  re-checks for longer values (P1-14b).
- `urdr-catalog`: keep the value index up to date when documents are
  stored, replaced and deleted, and skip it for collections that turn
  indexing off (P1-14b).
