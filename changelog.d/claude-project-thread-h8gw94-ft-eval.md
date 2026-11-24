- `urdr-xq-exec`: evaluate XQuery Full Text 3.0 `contains text`, with every
  selection, positional filter and match option, thesauri and stop-word
  lists from the available documents, and score variables (FT-06). The W3C
  Full Text test suite passes at 99% and is gated at 85% in CI.
- `urdr-fulltext-core`: the `xqft` module, matching that follows the Full
  Text formal semantics; English stemming with `rust-stemmers` (FT-06).
