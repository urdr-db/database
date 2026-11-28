# Track: production readiness

Things an operator needs before running Urdr for real: data written by one build must keep working after an update, the operator must be able to see how the server is doing, and the data must be recoverable without Urdr's own format (PR-04, from the audit of database basics on 27 Nov 2026).

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| PR-D1 | What a database's format version covers | Decided by Martin (22 Nov 2026): one data-format version kept inside each database, bumped by any change to how pages, nodes, the catalog or indexes are encoded. Chosen over a version file in the data folder (lost when a database folder is copied or restored elsewhere) and over the page-only version (misses encoding changes, so old data could be misread) |
| PR-D2 | How an upgrade rewrites old data | Decided by Martin (22 Nov 2026): write an upgraded copy, swap it in, and keep the old database as a backup. Needs twice the disk space while it runs. Chosen over rewriting in place (a crash halfway damages the only copy) and over dumping to XML and reloading (slow, rebuilds every index) |
| PR-D3 | When old data is upgraded | Decided by Martin (22 Nov 2026): by an explicit `urdr upgrade`; the server refuses old data with a message saying so, and `urdr serve --upgrade` upgrades at start for containers. Chosen over upgrading on every start (a surprise long start, no chance to back up) and over the command only (a manual step in container setups) |
| PR-D4 | Where metrics are shown | Decided by Martin (22 Nov 2026): natively in Studio for administrators, and on an opt-in Prometheus page on a listener of its own (decision `server-metrics`) |
| PR-D5 | The diagnostic log's format | Decided by Martin (22 Nov 2026): text by default, JSON lines on request (decision `diagnostic-log`) |
| PR-D6 | Where an export runs | Decided by Martin (28 Nov 2026): on the client, like import (decision `xml-export`). Chosen over writing on the server's disk (needs file access the sandbox forbids, administrators only, and the copy stays on the same machine) |
| PR-D7 | How exactly an export captures one moment | Decided by Martin (28 Nov 2026): it lists and reads in one transaction, with the new `ListCollection.transaction` (protocol 1.18). Chosen over listing outside the transaction (documents stored or deleted meanwhile are missed) and over exporting from a backup (administrators only, twice the disk space) |
| PR-D8 | What an export includes | Decided by Martin (28 Nov 2026): documents, binary resources and collections now, declared indexes in the manifest next, users and grants never. Chosen over data only for good and over everything (who may read what, in loose files) |
| PR-D9 | Names files cannot hold | Decided by Martin (28 Nov 2026): written as `%XX`, with the manifest giving each file's stored name; two names one file system takes as one stop the export. Chosen over refusing such names and over a zip file |
| PR-D10 | An import meets an index of the same name, declared otherwise | Decided by Martin (28 Nov 2026): the import stops before storing anything and names the index; one declared the same is kept. Chosen over keeping the existing index (queries could differ from the exported database) and over replacing it (a live index silently changed) |
| PR-D11 | How backups get off the server's machine | Decided by Martin (28 Nov 2026): both, the schedule first: scheduled backups into a backups folder set in `urdr.toml`, keeping the newest N, then a download of a backup to the client (decision `backup-schedule`). Chosen over a download alone (a protocol change, and someone must run it) and over the schedule alone (no way off a hosted server) |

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

### PR-04 Export as plain files
- **Crates:** `urdr-client`, `urdr-shell`, `urdr-server`, `urdr-engine`, `urdr-http-api`; `spec/protocol` and `urdr-protocol` for `ListCollection.transaction` (maintainer review); the TypeScript client.
- **Do:** PR-D6 to PR-D9 (decision `xml-export`): `urdr export DATABASE FOLDER [COLLECTION]` and `\export`, reading in one transaction; listing in a transaction in the engine, the protocol (1.18), the server, the HTTP API, both clients and `\ls`; the manifest `urdr-export.json`, written last; an import that reads it, and an import into a database's top level; the TypeScript client's `exportPath` and a manifest-aware folder import. Then PR-D10: each collection's full-text and range indexes and a value index turned off, in the manifest, declared again on import, with `--no-indexes` to leave them out.
- **Done when:** an export imported into a new database gives the same collections, names, kinds and bytes, with names files cannot hold and an XML document without an `.xml` ending, in the Rust client, the shell and the TypeScript client, and an export by `urdr export` imports back through the TypeScript client; a transaction lists its own snapshot in the engine, both clients and HTTP; an export refuses a folder that is not empty, writes no manifest when it fails, and stops on a name the file system already has; an export's index settings are declared again on import in the Rust client, the shell and the TypeScript client, either client reading the other's manifest, an index of the same name declared otherwise stops the import before anything is stored, and one declared the same is kept.
- **Next:** done in Studio too (decision `studio-export`): Export to folder, or as a zip where the browser cannot open folders, and the declared indexes in Upload folder's summary.

### PR-05 Scheduled backups and a backups folder
- **Crates:** `urdr-engine`, `urdr-server`.
- **Do:** PR-D11 (decision `backup-schedule`): `[backups] folder` and `--backups-folder` for every backup, `urdr upgrade`'s too; `every`, `at`, `keep` and `databases` for backups the server makes by itself, marked in `backup.json`; deleting only older scheduled backups beyond `keep`; each run in the diagnostic log and on the metrics page.
- **Done when:** the engine keeps the newest scheduled backups and never deletes one made by hand; the settings are read from the file and flags win, with mistakes refused; a server started with a schedule backs up at its time, logs a failure and counts it on the metrics page.
- **Next:** PR-06.

### PR-06 Copying a backup off the machine
- **Crates:** `urdr-protocol`, `urdr-engine`, `urdr-server`, `urdr-client`, `urdr-shell`; `clients/typescript`.
- **Do:** decision `backup-transfer` (protocol 1.19, maintainer review): `TransferBackup` and `BackupTransfer` to list a backup's files and read them in pieces, and to upload such files, piece by piece, as a new backup; administrators only; `urdr backup DATABASE FOLDER [--id ID]` and `urdr upload-backup FOLDER DATABASE`, `\download-backup` and `\upload-backup`; `download_backup` and `upload_backup` in the Rust client, `downloadBackup` and `uploadBackup` in the TypeScript client for Node.js.
- **Done when:** a backup downloaded from one server and uploaded to another restores to the same documents, in the engine, the Rust client, the shell and the TypeScript client; only administrators may copy one; a path that leaves the backup is refused on both sides; a read is cut to the client's frames; an upload whose files are not those listed, or hold no backup, becomes no backup; an unfinished upload is gone after a restart.
- **Next:** done in Studio too: Settings › Backups downloads a backup into a folder, or a zip where the browser cannot open folders, and uploads such a folder.
