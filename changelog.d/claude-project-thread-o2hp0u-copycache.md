- `urdr-engine`: compacting a database writes the copy with a page cache
  of at most 128 MiB, as a backup does, instead of one as large as the
  database's own. With the default 1 GiB cache, compacting the 1 GB
  dictionary held 2.2 GB of pages; it now holds 1.15 GB (performance
  lane after P1-33).
- `urdr-txn`: a compaction or backup writes its copy's pages back in
  runs whenever half of the copy's cache holds unwritten pages, instead
  of one page at a time as the cache evicts them. With the smaller cache
  above, compacting the 1 GB dictionary takes 47 s instead of 53 s.
