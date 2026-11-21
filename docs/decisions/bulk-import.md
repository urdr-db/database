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
