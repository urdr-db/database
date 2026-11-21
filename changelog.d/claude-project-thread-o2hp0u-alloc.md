- `urdr-server`: the `urdr` program uses the mimalloc memory allocator
  (decision `memory-allocator`). The 100 MB dictionary benchmark loads in
  about 18 s instead of 25 s, and its lookups are 10 to 35% faster at the
  99th percentile; peak memory during the load is about 14% higher.
