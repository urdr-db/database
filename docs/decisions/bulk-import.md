# Bulk import

Taken on 21 Nov 2026 by the maintainer, for the performance work after
the first comparison with BaseX and eXist-db (decision
`database-comparison`).

A big import turns the value index of the collection it loads off,
stores the documents without value index entries, and at its end builds
the index once: the entries of every document are sorted in runs, merged
with the entries other collections keep, written page by page with
`btree::BulkLoad`, and swapped in under the index tree's root
(`VTree::rebuild`). While the index is off, each document is visible as
soon as it is stored, and lookups in that collection are correct but
take the slow path, as for a collection with `path_index` off. A build
cut short leaves the index off; the server finishes it when the database
opens.

Why: at 100 MB of dictionary XML, value index writes took 39% of the
database thread's time during a load. Each entry was a tree walk, a log
note and an undo record, about 0.8 of the 1.15 GB logged, and the log's
size set how often checkpoints paused the load.

Readers see each document as it arrives, chosen over one transaction for
the whole import (nothing visible until the end, a crash loses all of
it, and its undo records pile up) and over keeping one entry at a time
(load stays at 44 s per 100 MB). This bends invariant 9 (indexes change
in the same transaction as their data): an index that is off is never
read, so it never disagrees with the data, and turning it on again
builds it in one step.

The work comes in four pull requests: the rebuild of a versioned tree
(`urdr-txn`, `urdr-bufmgr`), the value index rebuild from the documents,
the "building" state of a collection's index, and the protocol requests
the import uses.

## Extended: full-text and range indexes (24 Nov 2026, Martin)

A bulk import's mark now defers the collection's full-text and range
indexes too. Documents are stored without their entries; searches read
the units' text and range comparisons walk the nodes, with the same
answers, until the build. The build runs after the value index rebuild:
each full-text index is cleared and built from the documents straight
into packed shared records (`FullTextIndex::build`), and each range index
is cleared and built by sorting its entries first and writing them in key
order (`RangeIndex::build`). Nothing reads these indexes until the mark
is cleared, so the full-text build commits every 16 documents: one
transaction for all of it held a lock, a copy of the key, for every entry
and took the 1 GB load to 3.5 GB of memory. A range index build computes
the keys on helper threads (decision `parallel-builds`; the engine's
XQuery key evaluator makes one evaluator per thread), and writes the
sorted entries in place, page by page and unlogged, like the value index
rebuild: computing Czech collation keys on one thread and logging each
entry took 175 of the 423 s left at 1 GB. The mark is cleared only
after the last commit, so a crash in between builds again at the next
open. A value index turned on or off with `set_value_index` still defers
the value index alone.

Why: with only the value index deferred, at 100 MB of dictionary XML the
full-text index's writes took about 37 of the load's 63 s and the lemma
range index about 17 s, and once the indexes outgrew the page cache at
1 GB nearly every write waited for the disk. On the 1 GB dictionary on a
4-core test machine, the load went from 1,651 s to 216 s, and since the
full-text index now comes out packed, packing went from 620 s to 0 and
compaction from 135 s to 67 s. Peak memory went from 3.25 GB to 1.36 GB,
partly because the benchmark now gives the compaction copy the 128 MiB
cache the server gives it, not the database's 1 GiB.

Chosen over keeping each file's full-text and range entries as it is
stored (searches stay fast during an import, but the load stays several
times slower) and over a separate index for newly stored documents merged
later (fast searches and loads, but a large new storage design). The
cost: during a large import, full-text searches and range lookups in that
collection are slow.

## Extended: one pass for all deferred indexes (25 Nov 2026, Martin)

The build at the end of a bulk import now reads the documents once. Each
document is read back and decoded one time, and that one decoded
document gives its value entries, its words in each full-text index and
its keys in each range index (`crates/urdr-catalog/src/build.rs`).
Before, the value index rebuild, the full-text build and the range index
build each read and decoded every document again. The three builders
share one memory budget of 64 MiB, in equal shares, where each had 64 MiB
of its own. A build cut short starts the whole pass again at the next
open or the next build.

The value index is swapped in with transactions held off, and the pass
before it commits transactions of its own (the full-text records, 16
documents at a time), so it cannot hold transactions off from its start.
The build therefore checks first that nothing else uses the database
(`Database::check_idle`), and at the end, once transactions are held off
for the swap, checks that the collections it built still hold exactly
the documents and indexes it read. If not, it fails as busy and the
marks stay: the indexes stay unread and the next build does the pass
again, as after a crash. Chosen over holding transactions off for the
whole build, which needs the full-text records and the range summaries
written without transactions (a larger change to how those are stored),
and over trusting that a database thread runs one job at a time (true
for the server, but nothing in the storage layer would enforce it, and
an index that misses a document gives wrong answers quietly).

Why, and what it gave: the performance review of 25 Nov 2026 counted
three decodes of each document and expected 30 to 60 s of the 1 GB load
back. On the 1 GB dictionary on a 4-core test machine the index build
went from 113.5 s to 81.3 s and the load from 186.0 s to 152.0 s, with
the same peak memory (1,433 MB before, 1,441 MB after) and the same
query times. Decoding once gave about 5 s of that: decoding already ran
on helper threads that had time to spare, so the time on the clock fell
less than the CPU time. Most of the rest came from a checkpoint after
the pass's last commit: the pages its transactions changed go to disk
together, before the page-by-page writes of the range and value indexes
fill the page cache and push them out one at a time. A shared budget of
192 MiB built no faster than 64 MiB and peaked 190 MB higher. The cost of
the smaller shares: the full-text postings are written in more batches,
so that index is 5% larger (347 MB, not 331 MB) until it is packed or the
database compacted. What is left of the build is mostly writing: the
bulk-loaded pages of the value and range indexes (1.8 GB), and the
full-text records, which still go through logged transactions.
