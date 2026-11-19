- `urdr-xq-plan`: add the path index hook: `use_path_index` turns paths
  from the document node into index scans with a walking fallback, and
  `EXPLAIN` shows them (P1-02).
- `urdr-xq-exec`: run index scans from host-supplied `IndexResults`,
  falling back to walking the document (P1-02).
- `urdr-engine`: read path index entries with the context document before
  a query runs, and use them for every path that fits (P1-02, P1-14).
