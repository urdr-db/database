- `urdr-index`: the path-value index keeps one entry per node, keyed by the
  folded value with the exact value beside it, and a small marker instead of
  the text of elements that only wrap other elements, so it takes about half
  the space. Existing indexes are rebuilt on open (decision 74).
- `urdr-collation`: `fold_prefix` gives the folded key that every value
  starting with an exact prefix begins with.
