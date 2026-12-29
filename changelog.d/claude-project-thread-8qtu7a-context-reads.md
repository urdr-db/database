- `urdr-engine`, `urdr-xq-plan`: a query that looks at its context document
  only through paths an index answers (`//entry[@id = "e5"]`) reads only
  the parts it needs, for updates as well as searches (decision
  `context-reads`). In a 20 MB document a small
  edit takes 7 ms instead of 2 seconds, and the first search 26 ms instead
  of 380.
