- `urdr-nodestore`: storing a document builds its records straight from
  the parser instead of keeping all of its events, and keeps records and
  node links smaller in memory. The server parses into records on the
  caller's thread and frees the text first. Storing a 94 MB document now
  peaks at 1.4 GB instead of 3.3 GB and takes 15 s instead of 18 s.
- `urdr-bench`: `urdr-storebench` times one large document's store and
  reports peak memory for each step.
