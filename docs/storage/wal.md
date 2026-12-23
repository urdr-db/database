# Write-ahead log (`urdr-wal`)

The write-ahead log (WAL) makes committed transactions survive a crash.
Before a change reaches the data file, a record describing it is appended
to the log and the log is synced. After a crash, recovery reads the log
back and replays what the data file is missing.

## Decisions (P0-16)

1. **One log per database.** Each database directory has its own log.
2. **Redo only.** There is no undo log. MVCC versions carry the ID of the
   transaction that wrote them, so a transaction with no commit record is
   simply treated as aborted.
3. **Commits wait for the sync by default.** `Wal::commit` returns only
   once the commit record is durable. Callers that opt into relaxed
   durability append the commit record and let a background task call
   `Wal::flush_all` at most 100 ms later.
4. **Mid-log damage stops recovery.** A damaged record is accepted as the
   end of the log only if nothing written later proves it was durable.
   Otherwise opening fails with `WalError::MidLogCorruption`.

## Files

A log lives in one directory:

| File | Contents |
| --- | --- |
| `wal.ctl` | Control block: database ID, segment size, first live segment |
| `wal-<16 hex digits>` | Segment `n`, preallocated to the segment size |

The control block is 4096 bytes with a CRC-32C over bytes 0..60 stored at
60..64. It is replaced atomically: written to `wal.ctl.tmp`, synced,
renamed over `wal.ctl`, then the directory is synced.

Each segment starts with a 4096-byte header block: magic `URDRWAL\n`,
format version (1), database ID, segment size and segment index, with a
CRC-32C over bytes 0..60 stored at 60..64. The default segment size is
16 MiB, like PostgreSQL's: after a checkpoint one segment is left, so this is
the log's size at rest. It must be a multiple of 4096 and at least 64 KiB.
A database keeps the segment size it was created with; compaction writes
the copy with the size it is given.

## LSNs

An LSN (log sequence number) is a byte position in the log:
`segment index × segment size + offset in the segment`. LSNs only grow,
so comparing two LSNs tells which record came first. The first record of
a segment is at offset 4096, after the header.

## Records

Records are 8-byte aligned. Each has a 48-byte header, then the body:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | Length of header plus body |
| 4 | 4 | CRC-32C of bytes 8..length |
| 8 | 8 | The record's own LSN |
| 16 | 4 | Epoch |
| 20 | 1 | Kind |
| 21 | 1 | Flags: bit 0 set when runs of zero bytes are left out of the body |
| 22 | 2 | Reserved (0) |
| 24 | 8 | Transaction ID, or 0 |
| 32 | 8 | Previous record of the same transaction, or 0 |
| 40 | 8 | `durable_before`: the durable LSN when the record was appended |

Kinds: 1 segment end, 2 commit, 3 abort, 4 checkpoint (body: the 8-byte
redo LSN), 5 page image (body: the 8-byte page ID, then the page), 6 page
allocated and 7 page freed (body: the 8-byte page ID; see
`docs/storage/page-store.md`). Kinds from 64 belong to callers.

**Zero runs.** Logged page images are mostly the empty middle of a page.
A writer leaves every run of at least 64 zero bytes out of the stored
body and sets flag bit 0; the stored body then starts with the number of
runs (4 bytes), each run's offset in the full body and length (4 + 4),
and the remaining bytes follow in order. Reading puts the zeros back, so
callers see the full body. This cut the log of a 10 MB dictionary load
by about 30%. Logs written before the flag existed read unchanged.

Finding the runs must be cheap, because every record is searched and most
have none: a typical record is a short note about one key. A run of 64
zero bytes or more always covers a whole 32-byte block that starts at a
multiple of 32, so the writer tests only those blocks, eight bytes at a
time, and measures a run to both ends when it finds one all zero. The
runs are the same ones a byte-by-byte search finds, so the bytes in the
log are the same.

A record is valid only at the LSN stored in it, so stale bytes from an
earlier use of the same position are never mistaken for a record there.
When a record does not fit in the rest of a segment, a segment-end record
is written (if there is room for its header) and the record goes to the
next segment.

## Writing and group commit

`append` encodes the record into an in-memory buffer and returns its LSN
at once. It searches the body for zero runs once, and uses the result both
to work out how much room the record takes and to encode it; the body goes
from the caller straight into the buffer. `flush(upto)` makes every record before `upto` durable: it writes
the buffered bytes and calls `sync_data` on each segment touched. While
one flush is running, other callers wait for it and then check whether
their records are now durable; if not, one of them starts the next flush.
So fifty transactions committing together cost about two syncs, not fifty.

The buffer holds every record appended since the last flush, and the log
sets no bound on it. `urdr-txn` flushes it after a write once more than
two segments wait, so a large transaction keeps little of its log in
memory (see `mvcc.md`).

The last block of the log is usually only partly filled. Each flush writes
that whole block again with the new records added; the bytes already in
it are identical, so a torn write of that block cannot damage a record
that was already durable.

A failed `sync_data` poisons the log: every later call returns
`WalError::Poisoned`. The operating system may have dropped the unwritten
data, so retrying could report data as durable when it is not. Reopening
the log recovers from what reached the disk.

A write the disk had no room for poisons the log too. `Wal::failure` tells
the two apart: after a write that found the disk full, nothing that was
accepted is in doubt, and the engine opens the database again by itself
once there is room. After any other error, or any failed sync, it leaves
that to the administrator.

## Recovery

`Wal::open` reads segments in order, starting from the first live segment
named in `wal.ctl`, and accepts records while they are valid. The first
invalid record marks the end of the log, and then:

- **Torn tail.** If no later valid record has `durable_before` past the
  invalid position, the invalid bytes were never durable (a crash during
  the last flush). They are discarded.
- **Mid-log corruption.** If a later valid record has `durable_before` past
  the invalid position, that position was durable when the later record
  was written, so the disk lost data it had acknowledged. Opening fails.
- **Unreadable segment.** A segment that is missing, too short or has an
  invalid header is the end of the log only if neither it nor a later
  segment holds a valid record of this epoch or a newer one: then its
  creation was cut short. A header is synced before the segment's first
  record is written, and a segment is synced before the next one is made,
  so any such record proves that the segment was whole once. Opening then
  fails as for mid-log corruption.

Each open starts a new **epoch**, one higher than the highest seen. Records
must not go back in epoch, so bytes left beyond the end by an earlier epoch
are ignored even when new records end exactly where an old one started.

`Recovered` returns the redo start (the redo LSN of the last checkpoint,
or the start of the log), the end of the log, and every record from the
redo start on. `Recovered::committed` lists transactions with a commit
record.

Before the log writes to a segment for the first time in a process, it
writes and syncs the segment's header and directory entry again, even if
the file already reads back a valid header. What a read returns can be
cached data that never became durable: a crash while the segment was
created, or a failed sync whose writes the operating system dropped.
Rewriting identical bytes is harmless; trusting the cache would let a
later crash take the whole segment with it. The crash suite found this.

For the same reason, recovery writes the end of the log again and syncs it
before it reports the log as durable: from the last record's
`durable_before`, which is usually one block, to the end. The records there
can come from a process that was killed between its write and its sync, or
whose sync failed. They become part of the database when it opens, so a
power cut must not take them back.

## Checkpoints and truncation

`Wal::checkpoint(redo)` appends and syncs a checkpoint record naming the
LSN from which redo must start. `Wal::truncate_before(redo)` then removes
every segment that ends before it: it first records the new first segment
in `wal.ctl`, then deletes the old files, so a crash in between leaves
unused files rather than a reference to a missing one.

`Wal::file_names(fs, dir)` lists the log's files: `wal.ctl` and every
segment from the first one it names to the last that exists.
`Wal::remove_files(fs, dir)` deletes the whole log: every segment from the
last down to index 0 (so also any that a crash left before the first),
then `wal.ctl`; interrupted, it can run again. Compaction (`mvcc.md`) uses
both to replace a database's log with a copy's.

## Tests

`crates/urdr-wal/tests/wal.rs` runs the log on the real file system
through `PoolFs`, wrapped to count and fail syncs: reopen cycles, segment
rollover and exact boundaries, group commit, poisoning, torn tails, stale
bytes from older epochs, mid-log damage within and across segments,
damaged, cut and missing segments, checkpoints and truncation. Property tests in `format.rs` check that
records round-trip, that any flipped bit is detected, that the search for
zero runs finds exactly what a byte-by-byte search finds, and that a
record encoded by `append` is byte for byte what `encode_record` writes.

`crates/urdr-wal/tests/crash.rs` is the acceptance suite. It runs the log
on the simulated disk (`urdr-sim`): four writers append and commit, a
checkpointer checkpoints and truncates, and a crash at a random moment
drops, tears and reorders unsynced writes. Each seed does three crash and
recovery cycles. After each recovery, every record of every acknowledged
commit from the redo start on must be back byte for byte, the redo start
must not be older than the last acknowledged checkpoint, and nothing that
was never appended may appear. A second sweep also fails 2% of syncs; a
failed sync is fatal, so the process "dies" and recovers.

Plain `cargo test`, and so every pull request, runs 1,000 seeds
(`URDR_SIM_RUNS` overrides it). The nightly simulation workflow
(`.github/workflows/simulation.yml`) runs 10,000 seeds on Linux, and the
release workflow (`release.yml`) runs them on Linux, macOS and Windows, in
release mode:
`URDR_SIM_RUNS=10000 cargo test --release -p urdr-wal --test crash`.
A failure prints its seed; `URDR_SIM_SEED=<seed>` replays it exactly.
