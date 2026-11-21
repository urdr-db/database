- `urdr-engine`: a top-N prefix lookup in ascending root, Czech, Slovak
  or English order, such as the first 50 lemmas starting with `str`,
  stops reading the value index once nothing later can be among the
  first 50. In the 1 GB dictionary, prefix lookups take 9 ms at p99
  instead of 68 ms (decision `prefix-early-stop`, performance lane
  after P1-33).
- `urdr-index`: the value index files the few values that sort before
  what their folded keys say (a combining letter such as `uͦ`, an
  isolated Arabic vowel mark, a `čh`) apart, under their own key byte,
  and adds `ValueIndex::starts_with_until`. The entry layout is version
  4; an index of an earlier layout is rebuilt when its database opens
  (60 s for the 1 GB dictionary).
- `urdr-collation`: `Collation::folded_bound` and `FoldedBound`, which
  bound where strings sort from their folded keys.
