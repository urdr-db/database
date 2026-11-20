- `urdr-bufmgr`: a leaf whose keys arrive in order in its middle is split
  where they arrive instead of in the middle, so pages behind each run stay
  nearly full; a 10 MB dictionary load needs 12% fewer leaf pages (P0-18).
