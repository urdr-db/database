- `urdr-nodestore`: store documents in chunks of about 4 KiB instead of
  16 KiB, and read partial documents with less work per record; prefix
  lookups on the dictionary benchmark are about 40% faster, other index
  lookups 10–25% faster, for about 3% more disk space (decision
  `chunk-size`).
