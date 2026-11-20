- `urdr-engine`, `urdr-server`: each database now caches up to 1 GiB of
  pages by default instead of 128 MiB, set with `[storage] cache` in
  `urdr.toml` or `--cache-size` (decision `page-cache-size`). Loading the
  100 MB comparison dictionary drops from 92 s to about 56 s.
