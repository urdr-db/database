- `urdr-index`, `urdr-engine`: `ValueIndex::eq_each` and
  `starts_with_each` hand value index hits over one at a time, with their
  values borrowed, and a top-N lookup in ascending order keeps its first
  hits as they come, copying only their values. Lookups also no longer
  copy the folded value out of each key or collect each entry's nodes.
