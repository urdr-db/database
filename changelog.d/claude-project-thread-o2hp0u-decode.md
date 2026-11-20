- `urdr-nodestore`: decoding a stored document allocates less: short
  ORDPATH labels are kept inline, labels are rebuilt in one reused
  buffer, and linking nodes no longer copies parent labels. Reading a
  100 MB dictionary's 15,000-node file drops from about 5.4 ms to
  3.7 ms, which every query that reads whole documents gains.
