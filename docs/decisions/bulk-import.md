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
