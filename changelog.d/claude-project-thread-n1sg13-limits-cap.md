- `urdr-server`: decision `server-limits` records the before/after
  benchmarks behind the default for running queries, now 4 per processor
  core: with 2, quick lookups under heavy load waited behind slow searches.
