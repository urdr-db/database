- `urdr-nodestore`: a partial read steps over the records it does not
  keep instead of building and dropping them. At 100 MB in the
  comparison, the top-50 prefix lookup drops from about 83 to 30 ms at
  p99 and `path` lookups from 4.1 to 2.7 ms.
