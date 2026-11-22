# Track: production readiness

Two things an operator needs before running Urdr for real: data written by one build must keep working after an update, and the operator must be able to see how the server is doing.

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| PR-D1 | What a database's format version covers | Decided by Martin (22 Nov 2026): one data-format version kept inside each database, bumped by any change to how pages, nodes, the catalog or indexes are encoded. Chosen over a version file in the data folder (lost when a database folder is copied or restored elsewhere) and over the page-only version (misses encoding changes, so old data could be misread) |
| PR-D2 | How an upgrade rewrites old data | Decided by Martin (22 Nov 2026): write an upgraded copy, swap it in, and keep the old database as a backup. Needs twice the disk space while it runs. Chosen over rewriting in place (a crash halfway damages the only copy) and over dumping to XML and reloading (slow, rebuilds every index) |
| PR-D3 | When old data is upgraded | Decided by Martin (22 Nov 2026): by an explicit `urdr upgrade`; the server refuses old data with a message saying so, and `urdr serve --upgrade` upgrades at start for containers. Chosen over upgrading on every start (a surprise long start, no chance to back up) and over the command only (a manual step in container setups) |
| PR-D4 | Where metrics are shown | Decided by Martin (22 Nov 2026): natively in Studio for administrators, and on an opt-in Prometheus page on a listener of its own (decision `server-metrics`) |
| PR-D5 | The diagnostic log's format | Decided by Martin (22 Nov 2026): text by default, JSON lines on request (decision `diagnostic-log`) |

## Packages

### PR-01 Data-format version and `urdr upgrade`
- **Crates:** `urdr-engine`, `urdr-server`; `urdr-txn` for the copy (maintainer review).
- **Do:** PR-D1 to PR-D3: a data-format version in every database, written when it is created; opening a database of an older version fails with a message naming `urdr upgrade`, of a newer one with a message naming the build; `urdr upgrade` and `serve --upgrade` copy, swap and keep a backup; a compatibility test that opens a database written by an earlier build, kept in `testdata/`.
- **Done when:** the compatibility test passes; an upgrade test with a stand-in step shows the copy, the swap and the backup, and a crash at any point leaves either the old or the new database.

### PR-02 Diagnostic log
- **Crate:** `urdr-server`.
- **Do:** PR-D5: the server's own events to standard error through `tracing`, `--log-format` and `--log-level`, and the same under `[log]` in `urdr.toml`.
- **Done when:** the settings are read from flags and file; the server's start-up messages go through the log.

### PR-03 Metrics
- **Crates:** `urdr-server`, `urdr-http-api`; then `spec/protocol`, `urdr-protocol`, the TypeScript client and Studio (maintainer review for the protocol).
- **Do:** PR-D4: counters for connections, requests and logins by kind and outcome with durations, HTTP API requests by status, database sizes; `--metrics-listen` serving them to Prometheus; then a protocol request that gives them to administrators and a Studio page that shows them.
- **Done when:** unit tests check the counts and the page; the listener answers `GET /metrics`; Studio shows the metrics to an administrator and refuses others.
