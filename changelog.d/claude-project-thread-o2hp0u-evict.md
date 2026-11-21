- `urdr-bufmgr`: dropping a page from the cache no longer searches every
  cached page for it: the clock looks just behind its hand first. That
  search took a third of the database thread's time while compacting
  the 1 GB dictionary; compaction now takes 52 s instead of 64 s, and
  the whole load 164 s instead of 179 s (performance lane after P1-33).
