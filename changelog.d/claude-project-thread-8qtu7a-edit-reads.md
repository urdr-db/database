- `urdr-engine`, `urdr-catalog`, `urdr-index`, `urdr-nodestore`: an update
  query that finds its nodes by an index reads only those nodes, the
  elements above them and their neighbours, not the whole document (U-10,
  #633, decision `edit-reads`). Changing one entry of a 20 MB document
  takes about 5 ms, where it took 2 s.
