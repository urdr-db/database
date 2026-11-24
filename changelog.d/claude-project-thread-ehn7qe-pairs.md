- `urdr-fulltext`: keep each two common words next to each other (such as
  "a a" or "k tomu") as one more term, so phrases of common words read one
  short list: at the 1 GB dictionary the first 20 hits of "a a" take 23 ms
  instead of 70. Full-text indexes are rebuilt once on upgrade (decision
  `fulltext-common-pairs`).
