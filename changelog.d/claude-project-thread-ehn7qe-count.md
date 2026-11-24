- `urdr-engine`: `count`, `exists` and `empty` of an `ft:search` that a
  full-text index answers over all its units take the number of hits from
  the index without reading any document (68,000 hits at 1 GB: 3.3 s to
  0.35 s).
