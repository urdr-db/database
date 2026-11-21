- `urdr-index`: storing a document no longer fails with "record of … bytes
  exceeds the limit of 987" (`urdr:STOR0001`) when it holds several long
  values that start the same, or very deep nodes: value and path index
  lists now close before an entry would pass the B+tree's limit.
  Performance lane after P1-33.
