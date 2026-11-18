# Transactions and MVCC (`urdr-txn`, P1-10)

`urdr-txn` turns the page store, log and B+trees of one database directory
into a transactional store. Readers work from a *snapshot*: a fixed point
in commit order. Writers change records in place and keep the older
version behind, so a reader that started earlier still finds it. Readers
never wait for writers and writers never wait for readers (invariant 10).

## Decisions

| Question | Choice | Status |
| --- | --- | --- |
| Where old versions live (D1-2) | Newest version in place, older ones in an undo chain (decision 26) | Decided by Martin |
| Where the undo chain and commit status are stored | Purpose-built undo pages and a transaction status array, not ordinary B+trees | Decided by Martin |
| One database per directory, each with its own log | Yes | Decided by Martin |

## The pieces

**The clock.** One counter hands out transaction IDs and commit
timestamps. Values are reserved in steps of 4096 in the meta tree, and a
value is handed out only after its reservation is logged; after a crash
the clock restarts above the last reservation, so an ID is never reused.

**Records.** Every record of a versioned tree (`VTree`) starts with a
17-byte header: a tombstone flag, the writer's transaction ID and a
pointer to the undo record of the older version.

**Undo pages** (page type 7). Each undo record holds the older version of
one record: who changed it (`by_txn`), who wrote the older version, the
pointer to the version before that, the tree and key, and the value. A
pointer is the page ID shifted left 16 bits plus the byte offset. Undo
pages are appended to in order and listed in the meta tree.

**The status array** (page type 8). One 8-byte slot per transaction ID,
1019 per page: 0 means no outcome yet, 1 aborted, anything else the commit
timestamp. A version is visible to a snapshot when its writer's slot holds
a timestamp at or below the snapshot's, or when the reader wrote it.

Both page types are new in the file format, so databases created by
`urdr-txn` set the incompatible feature flag `INCOMPAT_MVCC_UNDO` (see
`format.md`).

## Writing, committing, aborting

A write claims the record in an in-memory table: if another unfinished
transaction holds it, or the record's newest version was committed after
the writer's snapshot, the write fails with `WriteConflict` (first writer
wins; no waiting). Otherwise the older version is appended to an undo
page and the new version replaces it in place.

**Commit** takes a timestamp, writes it into the status slot and makes the
log durable. That status record is logged after every change of the
transaction, so once it is durable, all of them are. Commits that arrive
together share one log sync (group commit). New snapshots see a commit
only once it and every commit with a lower timestamp are durable.

**Abort** walks the transaction's undo records backwards and puts each
older version back in place (or removes a record the transaction
inserted), then marks the transaction aborted. A transaction dropped
without commit or abort is rolled back at the next `begin`.

## Logging and recovery

Undo and status pages share the buffer manager and the log with the
B+trees. A change is a `PAGE_WRITE` record (kind 64: page ID, offset,
bytes), preceded by a full page image on the page's first change after a
checkpoint, as for B+tree pages. A new page is logged as an image.

Opening a database runs B+tree recovery and `pages::recover` (the same
replay for undo and status pages), then scans the undo pages: every
transaction with undo records but no outcome was running at the crash, so
its changes are rolled back and it is marked aborted. Rolling back twice
is harmless: a record is restored only while its newest version is still
the transaction's.

## Not yet (when P1-10 widens)

- Serializable isolation (SSI).
- Garbage collection: undo pages and tombstones are kept for now, and
  startup scans every undo page. GC will drop undo pages no snapshot can
  reach, which also bounds the startup scan.
- The Elle-style isolation checker over 10,000 seeds.

## Tests

`crates/urdr-txn/tests/txn.rs`: snapshot visibility, write conflicts,
abort and drop, size limits, reopen after a crash with an uncommitted
transaction, and a crash suite: a worker commits and aborts random
writes, a crash at a random moment drops, tears and reorders unsynced
writes, three times per seed; every acknowledged commit must survive and
nothing of an unfinished transaction may.
