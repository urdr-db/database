- `urdr-xq-exec`: a condition (`if`, `and`, `or`, `where`, a quantifier,
  a window's `when`, a predicate that is never a number) gets its truth
  value from a comparison, a forward step or an operator of one item
  without a stream of items; a general comparison takes a literal right
  side as it is and reads a left side such as `@id` straight from its
  axis; and the table that says whether a predicate reads `last()` uses a
  hash of one multiplication. An element tested with `[@id]` takes about
  1,200 CPU instructions instead of about 6,100, and one tested with
  `[@id = 'x']` about 1,600 instead of about 3,800. Results and errors
  are unchanged, with the exception below (performance review finding Q4,
  stage 2).
- `urdr-xq-exec`: `fn:not` and `fn:boolean` read their argument as far
  as `if` does instead of computing and holding all of it first, so
  `not(//entry)` stops at the first entry. An error behind the first
  node of such an argument (`not((<a/>, 1 idiv 0))`) is no longer raised.
- `urdr-xq-plan`: `//x[p]` becomes `descendant::x[p]` also when `p` gives
  only nodes (`[@id]`, `[author/name]`) and does not ask for the position
  or the size, as it already did for a boolean `p`, so those nodes are no
  longer walked twice.
