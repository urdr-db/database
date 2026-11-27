- `urdr-index`: a document's path-value index entries are built in one
  shared buffer and sorted in place, instead of as two vectors per
  element and attribute: storing the 104 MB XMark document goes from
  about 6.2 to 5.4 s, with the same entries (P1-14b).
