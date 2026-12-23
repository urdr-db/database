- `urdr-engine`: a query that has to hold more documents of a collection
  than its memory limit has room for, such as a sort over a large
  collection, puts documents back and reads them again when it needs
  them. It gets slower and no longer fails with `urdr:LIMT0001`. The
  documents count at the size of their trees, toward the memory of all
  queries too (decision `documents-put-back`).
