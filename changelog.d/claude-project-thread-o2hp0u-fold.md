- `urdr-index`: make a document's value entries in one pass over its
  records instead of finding every node and reading its string value, and
  look up each name's path once per parent path. Building the value index
  of the 100 MB dictionary takes 9.1 s instead of 10.4 s, and storing it
  with the index kept 36.4 s instead of 39.9 s.
- `urdr-collation`: fold Latin text (Latin-1, Latin Extended, General
  Punctuation) character by character from a table made once with the
  full rules, skipping ICU4X; the folded keys do not change. Building the
  value index of the 100 MB dictionary takes 10.4 s instead of 12.0 s.
