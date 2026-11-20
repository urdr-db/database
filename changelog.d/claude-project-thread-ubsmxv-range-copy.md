- `urdr-index`: the range index no longer keeps a second copy of each
  entry to find a document's entries; it computes them again on removal,
  checked against a per-document count and checksum, and reads the whole
  index when they no longer match; an index of the older layout is rebuilt
  when the catalog opens (decision `range-index-removal`, P1-14c).
