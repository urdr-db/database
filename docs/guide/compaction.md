# Compaction and disk space

## Why the file grows

A database file grows as you load and change data, and it does not shrink
by itself. Space freed by deletes and by old versions of changed data is
reused for new data, but the file keeps its length, and pages filled in
random order stay partly empty. It is like a notebook where you cross out
old entries: there is room on the old pages, but the notebook never gets
thinner.

**Compaction** copies the database, packed tight, into fresh files that
replace the old ones (decision 77), like `VACUUM` in SQLite or PostgreSQL.
Before copying, it also packs the full-text index into shared records (see
[Full-text search](full-text.md#disk-space)). In the dictionary benchmark
this roughly halves the data file.

## When it runs

Decision `compaction-schedule`:

| Trigger | When |
| --- | --- |
| You ask | `urdr compact DB`, `\compact DB` in the shell, or `Session::compact_database` in Rust. |
| After a big import | When `urdr import` stored **16 MB of XML or more**, and the user has `manage` on the database. |

`urdr import --compact` compacts after any import; `--no-compact` never
does. Urdr does not compact on its own when idle, so the extra work only
happens when someone chose it.

```sh
URDR_PASSWORD=... urdr compact --ca server.crt library
# compacted library: 1204331 records, 137.4 MB -> 61.2 MB in 4.3 s
```

## What to expect

- **Needs** `manage` on the database, and free disk space for the copy
  while it is made (up to the size of the compacted database).
- **Memory**: up to 128 MiB for the copy's pages, on top of the
  database's own page cache (`--cache-size`). The copy fills each page
  once and never reads it again, so it needs no larger cache.
- **Queries and changes go on** while the copy is made, a little more
  slowly. What changes meanwhile is added to the copy. Only at the end,
  when the new files take the place of the old ones, requests wait for a
  moment: about a tenth of a second for 1 GB of XML in our test (decision
  `online-compaction`).
- That moment has to be **quiet**: no open transaction, no backup under
  way, no query that is still going through a collection, no result that
  still reads documents. (A result nobody has read from for five minutes
  no longer counts.) The compaction waits for it. If none comes for
  **10 minutes**, it stops with an error, throws the copy away, and leaves
  the database as it was. Try again at a quieter time.
- It is **refused at once** while a transaction is open, because that is
  most often your own.
- Beside someone who saves large documents without a break it takes
  several times longer, because it gets about a fifth of the database's
  time, and the wait at the end can take a few seconds. If it cannot follow
  the changes, it slows them down until it has ended.
- Exit code 0 on success, 2 with the error on standard error.

A [backup](backups.md) is the same packed copy, kept aside in the data
directory instead of replacing the database.

## How we measure disk use

The target is a database at most **3 times** the size of its XML,
indexes included. See [How Urdr is measured](measurements.md#disk-size).
