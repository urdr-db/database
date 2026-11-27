- `urdr-storage-page`: a B+tree page split writes both halves by appending
  the entries in key order instead of copying each one out and inserting it
  again; the pages are byte for byte the same, and a split costs about 40%
  fewer instructions (P0-18b).
