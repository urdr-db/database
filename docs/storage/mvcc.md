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
| How garbage collection knows which versions readers need (decision 53) | Readers register their snapshot while reading | Decided by Martin |

## The pieces

**The clock.** One counter hands out transaction IDs and commit
timestamps. Values are reserved in steps of 4096 in the meta tree, and a
value is handed out only after its reservation is logged; after a crash
the clock restarts above the last reservation, so an ID is never reused.

**Records.** Every record of a versioned tree (`VTree`) starts with a
17-byte header: a flag byte (bit 0: tombstone), the writer's transaction
ID and a pointer to the undo record of the older version.

**Settled records** (decision 78). A record that every snapshot sees, with
no older version anyone could need, has a 1-byte header instead: the flag
byte `0x80`, then the value. Its writer is taken to be transaction 0,
which no transaction ever is (IDs start at 16) and whose commit
timestamp is 2, before every snapshot, so reads, write conflicts, undo
and garbage collection treat it like any record committed long ago. A
writer that changes a settled record moves it to an undo record as usual
(older writer 0, no older version) and writes a full header; rolling that
writer back restores the 1-byte form. Compaction writes every record
settled. With about 800,000 index entries per 10 MB of dictionary XML,
the 16 bytes saved per record come to about 1.3 times the XML.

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
page and the new version replaces it in place. The claim is kept by a
64-bit lock ID, a SipHash of the tree and the key with secret keys drawn
at every open, in the table and in the transaction until it ends; no key
is copied. Two records whose IDs collide conflict as if they were one,
which costs at worst a retry (decision `hashed-write-locks`).

**Sorted writes.** `VTree::put_sorted(txn, items)` writes a batch of
records in strictly increasing key order as a loop of `put` would, for
index entries that arrive sorted. It works through up to 1,024 records at
a time (`SORTED_CHUNK`). It claims every record of the chunk and reads
their older versions one leaf at a time (`BTree::get_sorted`), with the
same conflict check as `put`. It appends all their undo records, packing
those that fit on the tail undo page into one logged write of the records
and one of the page's used count (`Database::append_undos`). Then it
writes the new versions one leaf at a time (`BTree::put_sorted`). Every
undo record is in place before any record changes, as for `put`, so a
crash anywhere in a batch rolls back exactly the records it changed. The
formats are unchanged. The value index writes its entries this way. Loading
XMark at scale 1 (104 MB, `urdr-storebench`, four runs each) went from
about 10.5 s to 8.8 s: storing the document from 7.0 s to 5.8 s, and the
checkpoint from 1.9 s to 1.3 s, because the log is about 80 MB smaller.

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

The log keeps the records that are not yet durable in memory, and only a
commit, or the buffer manager writing back a page they changed, used to
make them durable. A transaction that writes a lot kept nearly its whole
log there until it committed: building the full-text index of the 1 GB
dictionary, one transaction, held about 0.8 GB of log on top of the page
cache. So a write, and each step of an abort, makes the log durable once
more than two segments of it wait (`LOG_SEGMENTS_IN_MEMORY`, 32 MiB with
the default segment size). That costs one log sync per two segments
written. Recovery rolls back a transaction that never committed whatever
of its log reached the disk, so writing it out early is safe.

Opening a database runs B+tree recovery and `pages::recover` (the same
replay for undo and status pages), then scans the undo pages: every
transaction with undo records but no outcome was running at the crash, so
its changes are rolled back and it is marked aborted. Rolling back twice
is harmless: a record is restored only while its newest version is still
the transaction's.

Each replay forgets a page where the log frees it. Garbage collection frees
undo pages, and a B+tree split may allocate the same page again before the
next checkpoint; the log then holds the page's writes as an undo page and
its changes as a tree page. Replaying the undo writes would put old undo
bytes over the recovered tree page, and the tree would come back damaged.

## Garbage collection

**Registered snapshots.** A `Snapshot` (from `Database::snapshot` or a
transaction) is registered with its database for as long as it or a clone
lives. The *horizon* (`Database::horizon`) is the oldest registered
snapshot, or what new snapshots see when there is none. A snapshot that is
never dropped holds collection back, so readers drop theirs when the read
ends.

**What can go.** An undo record holds the version that transaction
`by_txn` replaced. Only a snapshot that does not see `by_txn`'s change can
need it. Once `by_txn` aborted (its rollback is complete when the outcome
is recorded) or committed at or before the horizon, no snapshot in use or
taken later will read the record. Undo pages fill in order, so
`Database::collect_garbage` walks them oldest first and frees each page
whose records are all of that kind; it stops at the first page that still
holds a needed record, and never touches the page being written.

**Deleted records.** For each committed record on a freed page, the
collector looks at the current record of that key. If it is a deletion
marker written at or before the horizon, every snapshot in use and every
later one sees the key as deleted, so the record is removed from the
B+tree. The collector holds the key's write lock meanwhile; a writer that
hits that lock gets `WriteConflict`, as with any other writer.

**When.** `Database::checkpoint` collects garbage first, all of it. A
server collects it in parts instead, a few pages after each request
(`collect_garbage_until`), and checkpoints without it
(`write_checkpoint`). A snapshot held for long, such as a backup's beside
an import, holds back gigabytes, and collecting those at once kept every
request waiting for almost two minutes in a test. A page is unlisted from
the meta tree before it is freed, so a crash in between leaks at most one
page; both changes are logged like any other. Freeing old undo pages also
bounds the scan for unfinished transactions at startup.

The engine's database thread does both between requests, not only at
shutdown; without that, the dictionary benchmark's 100 MB load grew the
file 50% larger:

- It looks for garbage once 128 undo pages (1 MB) were begun since the
  last time. While there is some, it collects a piece after every job: for
  a quarter of the time that other jobs took since the last piece, at
  least 2 ms and at most 250 ms. If more old versions come than that
  collects, the pieces get longer, so that they do not pile up
  (`turns.rs`).
- It begins a checkpoint after a job once 256 MB were logged since the last
  one began (`log_since_checkpoint`, decision 62), and with no threshold
  after 30 seconds without work. Transactions go on while it is written
  (decision `checkpoints-beside-jobs`).
- When it stops, it collects for at most 5 seconds; the next start goes on
  with the rest.

The threshold is not lower because the first change to each page after a
checkpoint logs a full image of the page: loading 10 MB of the dictionary
logs about 875 MB, and checkpointing every 64 MB made the 100 MB load
three times slower. A crash replays the log since the last finished
checkpoint began: at most 256 MB until the next one begins, and 512 MB more
while it is written.

**Safety check.** A version's undo pointer always leads to a record written
by that version's writer. Reading follows a pointer only for a snapshot
that does not see the writer, which collection never leaves without its
records; a record of another transaction there is reported as corrupt
rather than read.

## Compaction

Garbage collection frees old versions, but the data file never gets
shorter: freed pages are reused only as the database grows again, and
pages that keys filled in random order stay partly empty. In the 100 MB
dictionary benchmark, empty space inside pages was 3.7 times the size of
the XML. `Database::compact_into(fs, target, config)` fixes both by
copying the database into fresh files that replace the old ones, like
SQLite's `VACUUM` or PostgreSQL's `VACUUM FULL` (decision 77, chosen over
repacking inside the same file, which would not shrink it).

**The copy.** `target` is an existing empty directory. The copy is a new
database with the same database ID. Every named tree is copied in key
order with `btree::BulkLoad`, which fills each page to 90% and writes it
once without logging it (decision `unlogged-copies`, see `btree.md`): the
copy is checkpointed before anything reads it, and a crash before that
discards it. A versioned tree (one opened through
`VTree::named`, which records this in the meta tree) gets only the newest
committed version of each record, read from one snapshot, and writes it
settled, with a 1-byte header (see Records). Other
named trees (the catalog's ID counters, the path summary, the name
dictionary) are copied byte for byte. The copy carries no old versions,
undo pages or free pages, and its clock starts afresh. The copy never
reads its pages again, so the engine gives it a small cache (128 MiB),
and whenever half of that cache holds pages not yet written, they are
written back together, in runs of neighbours (`flush_all`), instead of
one at a time as the cache evicts them.

**Writes pause.** `compact_into` fails with `TxnError::Busy` while a
transaction runs. From its start, the handle refuses new transactions with
`TxnError::Retired`, because a change committed during the copy would not
be in it; if the copy fails, the database takes transactions again.
Readers keep working on the old files throughout. When it returns, the
caller drops every handle and opens the database again. The server uses
the next way instead; this one is for upgrades of the format, which nobody
works beside.

**Beside transactions** (decision `online-compaction`).
`Database::begin_compaction` gives a reader like a backup's (below), and
transactions go on. From that moment the database also notes every change
that is committed: the pointers of its undo records, which name the tree
and the key.

1. The copy is written from the reader's snapshot, piece by piece.
2. `CopyReader::changes` reads the noted keys again, as they are now, and
   `CopyWriter::apply` puts them into the copy or drops them from it. That
   is repeated until little is left. A key that changes again is noted
   again, so the order of the rounds is enough.
3. `CopyReader::last_changes` closes the database to transactions
   (`TxnError::Retired`), which must not be running any more, and reads the
   rest, with all of the small trees without versions.
4. `CopyWriter::finish` makes the copy durable, and `Database::use_copy`
   writes the marker described next.

`Database::go_on_without_copy` gives up after step 3: it takes the marker
back first, if there is one, and only then lets transactions in again.
Otherwise a later open would swap in a copy that lacks their changes.

**The swap.** Once the copy is durable, a marker file `compact.ready` in
the database directory names the copy's directory and files. From then on
the copy wins, and `Database::open` finishes the swap before anything
else, so a crash at any point of it is finished by the next open:

1. While `compact.ready` exists: see that every file of the copy is there,
   and refuse to open the database if not. Then delete the old log
   (`Wal::remove_files`: every segment, newest first, including any a
   crash left before the first one, so none can be read as part of the
   copy's log, which has the same database ID; then the control file).
   Then rename the marker to `compact.moving`.
2. While `compact.moving` exists: move each of the copy's files into the
   directory, replacing the old data file, then delete the marker.

A crash before the marker leaves the old database as it was and a partial
copy in `target`, which the caller deletes before trying again. Moving a
file within one file system is a rename, so the copy must be on the same
file system as the database.

`target` must be inside the database directory. Of the path in the marker
only its last part counts: after a crash somebody may move the directory
or copy it, or start the server with another relative path to it, and the
copy goes along. What is at the old path then may belong to another
database.

**In the server** (decisions `compaction-schedule` and
`online-compaction`). The database's thread reads the records and the
changes a piece at a time, and the thread that asked writes them into the
subdirectory `compact` of the database directory. At a moment without open
transactions and unfinished reads the thread reads the last changes, waits
for the copy, closes the database, and opens it again, which swaps the
copy in; requests that arrived meanwhile then run on the compacted
database. Opening a database removes whatever an interrupted
copy left in `compact`. `Session::compact_database`, the protocol's
`CompactDatabase` request, `urdr compact DB` and `\compact DB` in the
shell run it on request; it needs `manage` on the database. An import
compacts at its end when it stored at least 16 MB of XML and the user may
compact (`urdr import --compact` always, `--no-compact` never).

**Backups** (decision `database-backup`). `Database::backup_into(fs,
target, config)` makes the same copy into `target` but writes no marker,
so nothing swaps it in, and the handle goes on as before. `target` then
holds an ordinary database directory that `Database::open` opens as the
database was when the copy began. A crash during a backup leaves the
database as it was.

**A piece at a time** (decision `copy-in-pieces`). A copy has two halves.
`Database::begin_copy()` gives a `CopyReader`, which holds a snapshot and
reads the records it sees, about as many bytes per call as the caller
asks for. A `CopyWriter` writes these pieces into the new database; it
touches nothing of the old one and may run on another thread. Transactions
begin and commit between the pieces of a backup, and one that was open
when it began may stay open: the snapshot does not see it. The trees
copied byte for byte have no old versions, so `begin_copy` reads them
whole at once. They only gain entries, apart from the marks of deferred
indexes, so an entry an unfinished transaction added is harmless.

While a `CopyReader` exists, garbage collection keeps what its snapshot
needs, and `VTree::rebuild`, `check_idle` and `compact_into` fail with
`TxnError::Busy`: a rebuild writes settled records, which the snapshot
would see. The engine keeps the reader on the database's thread, reads
for a few milliseconds per job, and writes the copy on the thread that asked for
the backup. The reader reads ahead (`BTree::prefetch_from`): 64 leaves at
a time, several reads at once.

## Rebuilding a tree

An index whose entries can all be computed again from the data is
cheaper to build in one go than entry by entry (decision `bulk-import`).
`VTree::rebuild(db)` returns a `Rebuild`: records pushed into it in key
order go page by page, unlogged, into a fresh tree (`btree::BulkLoad`),
and `Rebuild::finish` checkpoints, so every one of those pages is on
disk, then makes the tree's root a copy of the fresh tree's root in one
logged record (`BTree::replace_with`) and frees the old tree's other
pages. The tree keeps its root page and so its name.

The new records are settled: every snapshot sees them. So a rebuild
starts only when no transaction runs and no registered snapshot is older
than the newest commit, and until the `Rebuild` is dropped, new
transactions fail with `TxnError::Busy`. That includes the moment after
`finish`: the caller can record in plain trees what the swap made true
(the catalog clears its deferred value index marks this way) before any
transaction can see the new records without that record. The caller reads the data it
computes the records from through `Rebuild::snapshot`, which therefore
stays the newest.

A build that commits transactions of its own before it rebuilds a tree,
as the catalog's build of the indexes a bulk import deferred does, cannot
hold transactions off from its start. `Database::check_idle()` tells it
beforehand whether a rebuild could start now and still at its end: it
fails with `TxnError::Busy` while a transaction runs, a rebuild or a
backup is under way, or any snapshot is in use, also one of the newest
commit, which the build's own commits would make an old one. It changes
nothing and holds nothing off, so such a build must check for itself,
once its rebuild holds transactions off, that what it read is still what
is there.

A crash before the swap's record is durable leaves the tree as it was,
and the fresh pages allocated but unused until the next compaction; a
crash after it leaves the new records, and possibly some old pages not
yet freed. `finish` returns once the record is durable.

A rebuild that sorts more records than fit in memory, such as the value
index's (`docs/storage/indexes.md`), keeps its sorted runs in files next
to the database, through `Database::fs` and `Database::dir`.

## Transactions open across requests (`urdr-engine`, U-05)

Until U-05 every request ran in a transaction of its own, begun and
committed in one job on its database's thread. `Session::begin(database)`
now gives a `Transaction` that stays open between calls (decision U-D1),
like a shopping basket: the client adds stores, deletions and queries one
at a time, then pays for all of them together (`commit`) or puts the
basket back (`rollback`).

- **Where it lives.** A `Txn` cannot leave its database's thread, so the
  thread keeps the open ones by ID (`urdr-engine/src/txns.rs`). Each step
  is a job that finds its transaction there and works in it; jobs of
  other requests run in between.
- **What a step sees.** The transaction's snapshot, which includes its
  own earlier steps: retrievals, queries (`fn:doc`, `fn:collection`,
  index scans) and updating queries, whose changes join the transaction.
  Other requests see nothing of it until the commit.
- **Conflicts.** First writer wins, as for every transaction: a step that
  writes a record another unfinished transaction wrote, or one committed
  after this transaction's snapshot, fails with `urdr:TXN0001`; so does a
  single request that writes it. Different documents of one collection,
  with their path, value, range and full-text index entries, do not
  conflict.
- **A failing step.** One that fails before it wrote anything (a query
  error, a missing document, a name already taken, a parse error) leaves
  the transaction open. One that fails while writing, such as a write
  conflict, rolls the whole transaction back, because a transaction cannot
  undo half a step; later calls get `urdr:TXN0003`. (Decision U-D7, open,
  built with the recommended option.)
- **Ending.** `commit`, `rollback`, or dropping the handle, which rolls
  back. A transaction nobody touched for the idle timeout
  (`Engine::with_transaction_timeout`, five minutes by default) is rolled
  back by the thread, which wakes up for it; otherwise a client that went
  away would hold back garbage collection for ever. While a transaction
  is open the database cannot be compacted.
- **Crashes.** A crash loses open transactions and keeps committed ones,
  as for any transaction: `interleaved_open_transactions_survive_a_crash_whole_or_not_at_all`
  in `urdr-catalog` takes the steps of two transactions in turns with
  pauses and crashes at random moments.

`crates/urdr-engine/tests/transactions.rs` shows commit and rollback,
reading one's own writes, snapshot isolation between two open
transactions, write conflicts, failing steps, the idle timeout, and a
test in which threads move amounts between documents in multi-step
transactions while readers check that every snapshot holds the same
total.

## Not yet (when P1-10 widens)

- Serializable isolation (SSI).
- The transaction status array keeps one slot per transaction for ever
  (8 bytes each). Freezing old transaction IDs would let it be trimmed.
- A limit on how old a registered snapshot may get, and reporting of the
  oldest one.
- The Elle-style isolation checker over 10,000 seeds.

## Tests

`crates/urdr-txn/tests/txn.rs`: snapshot visibility, write conflicts,
abort and drop, size limits, reopen after a crash with an uncommitted
transaction, and a crash suite: a worker commits and aborts random
writes, a crash at a random moment drops, tears and reorders unsynced
writes, three times per seed; every acknowledged commit must survive and
nothing of an unfinished transaction may. Sorted writes: over 24 seeds,
one transaction writes a batch of up to 2,500 records with `put_sorted`
to one tree and with a loop of `put` to another, over committed history
with large values and deletes, and over records it wrote itself. Every
snapshot, older or its own, must see the same in both trees, before and
after a commit or an abort. Sorted writes conflict and refuse keys out of
order, repeated keys and values too large, writing nothing. A crash
before the commit rolls back a 3,000-record batch. A crash suite of
sorted batches requires that each batch survives whole or not at all.

`crates/urdr-txn/tests/gc.rs`: a property test runs random transactions
(writes, deletes, aborts), holds and drops snapshots and collects garbage
at random; after every step each held snapshot must still read exactly its
data, and at the end, with no reader left, at most one undo page remains.
Other tests show that a held snapshot holds collection back, that deleted
records are removed, that a database under steady updates stops growing,
and that crashes during collection (with checkpoints at random) leave a
database that opens, reads correct values and collects again.

`crates/urdr-txn/tests/compact.rs`: a compacted database holds exactly
the newest committed records of two versioned trees and a plain one,
after overwrites, deletes and aborts, in under 70% of the pages; the old
handle refuses writes but still reads; the swap happens on open and the
database takes writes after it. A compaction waits for running
transactions. A crash suite crashes at a random moment of the copy, the
swap or a retry, three times per seed, and requires the same contents and
a working database after each.

`crates/urdr-txn/tests/backup.rs`: a backup opens as a database of its
own holding exactly what was committed when it began; the original takes
writes at once and reopens as it is, not as the backup. Transactions that
had not committed when it began are not in it, backups may follow each
other, and a compacted handle refuses one. A simulated run writes, checkpoints
and collects garbage while the copy is read in pieces of random size, and
the backup still holds the moment it began. A crash suite crashes at a random moment of a backup,
three times per seed, and requires the same contents and a working
database after each.

`crates/urdr-txn/tests/rebuild.rs`: a rebuilt tree holds exactly the
pushed records, read from the rebuild's snapshot, while the other trees
keep theirs; transactions fail with `Busy` meanwhile, also after
`finish` until the rebuild is dropped, and afterwards change and roll
back rebuilt records like any others. Rebuilds reuse the
pages the previous one freed and survive a reopen. A rebuild waits for
running transactions and for snapshots older than the newest commit;
dropped unfinished, it changes nothing. `check_idle` refuses while a
transaction runs, a snapshot is in use or a rebuild is under way, passes
after each ends, also after a transaction dropped unfinished, and holds
nothing off. A crash suite crashes at a random
moment of a rebuild, three times per seed, and requires the old or the
new records (the new ones once `finish` returned), the other trees
unchanged and a working database after each.
