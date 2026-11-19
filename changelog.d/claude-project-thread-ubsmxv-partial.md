- `urdr-nodestore`: `NodeStore::read_partial` reads only the chunks holding the given
  nodes' subtrees and ancestors, so a lookup no longer decodes a whole document
  (P1-12, decision 60). `urdr-dictbench` reads its hits this way.
- `urdr-engine`: database threads checkpoint after 256 MB of log instead of 64 MB, since
  each checkpoint makes the next change to every page log a full image (decision 61).
