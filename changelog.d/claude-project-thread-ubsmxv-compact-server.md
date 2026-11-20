- `urdr-engine`: `Session::compact_database` compacts a database on its
  thread, between requests, so its files shrink to what the data needs;
  an import of 16 MB of XML or more compacts at its end (decision `compaction-schedule`).
- `urdr-server`: the `CompactDatabase` protocol request, `urdr compact DB`,
  `\compact DB` in the shell, and `urdr import --compact` / `--no-compact`.
