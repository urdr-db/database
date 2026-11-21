- `urdr-nodestore`: a partial read stops decoding a chunk once nothing
  after the current record in it is needed. At 100 MB in `urdr-compare`,
  prefix p99 drops from about 32 to 25 ms.
