- `urdr-engine`: compacting a database writes the copy with a page cache
  of at most 128 MiB, as a backup does, instead of one as large as the
  database's own. With the default 1 GiB cache, compacting the 1 GB
  dictionary held 2.2 GB of pages; it now holds 1.15 GB, in the same
  time (performance lane after P1-33).
