# Each database records its data-format version; `urdr upgrade` brings old ones up to date

Taken on 22 Nov 2026 by Martin, for production readiness (work package
PR-01, decisions PR-D1 to PR-D3).

**What the version covers.** The page format's major version says how
pages are laid out, but the records inside them (nodes, catalog entries,
index keys, full-text postings) change more often, and did change between
builds without it moving. So each database now records one *data-format
version* of its own, `DATA_FORMAT_VERSION` in `urdr-engine`, in the
versioned tree `urdr.format`. Any change to how anything is stored raises
it and adds an upgrade step. Databases made before the record existed are
version 1 and get the record when next opened. Chosen over a version file
in the data folder, which is lost when a database folder is copied or
restored elsewhere, and over the page version alone, which misses changes
to what records mean.

**When it is checked.** Opening a database whose version is not the
build's fails with `urdr:STOR0002`, before the catalog reads anything:
for an older one the message says to run `urdr upgrade`, for a newer one
that a newer build wrote it.

**How an upgrade runs.** `urdr upgrade` (with the server stopped) or
`urdr serve --upgrade` first backs each old database up into the backups
folder (decision `database-backup`). Then each step from one version to
the next runs as a compaction (decision 77) whose copy passes every record
through the step and records the next version, and the copy is swapped
in. A crash leaves the database whole at the version before or after the
step, and running the upgrade again carries on. It needs free disk space
for one more copy of the largest database. Chosen over rewriting in place
(a crash halfway would damage the only copy) and over dumping to XML and
loading again (slow, and every index is rebuilt). A step can change values
and drop records but not change keys; a change of keys needs a step that
sorts, added when one is needed.

**When.** Only when asked: `urdr upgrade`, or `--upgrade` on `serve` for
containers that start the server unattended. Chosen over upgrading on
every start, which gives a surprise long start with no chance to back up
first. `urdr upgrade --check` reports without changing anything.

**Older backups.** A backup is a database folder in the format of the
build that made it. Restoring one brings the restored copy up to date with
the same steps, and leaves the backup as it is (added with the first step,
decision `document-versions`). This is no upgrade on start: someone asked
for this copy, and what it was made from is still there.

**Compatibility test.** `testdata/format/` keeps databases folders written
by earlier builds, never changed; `crates/urdr-engine/tests/format_upgrade.rs`
upgrades and opens each with the current build (ARCHITECTURE.md invariant 3).
