# Unlogged copies

Taken on 21 Nov 2026 by the maintainer, for the performance work after
the first comparison with BaseX and eXist-db (decision
`database-comparison`).

A compaction or a backup builds every tree of its copy with
`btree::BulkLoad`: the records arrive in key order, each page is filled
to 90%, written once, and nothing about it is logged. The levels above
the leaves are built the same way, and the top page becomes the tree's
root. Every other change to a tree is still logged first. (Since decision
`online-compaction`, no change to the copy's trees is: what changed while
it was made is put in unlogged too, before the same checkpoint.)

Why it is safe: nothing reads the copy before `copy_files` has
checkpointed it, which writes every page back and syncs the data file.
A crash before then leaves an unfinished copy, which is deleted: a
compaction's `compact` directory is removed when the database opens, a
backup's `~` directory when the server starts. After the checkpoint the
copy's log starts afresh, and the first change to a loaded page logs its
image like any page's first change after a checkpoint.

Why: the copy used to put each record in turn, which logged a note per
record and the new page of every split, about as many bytes as the
copy itself, and went through every page of the tree once per record.
On the 100 MB dictionary, the whole load with its compaction went from
52.7 s to 44.3 s. The data on disk went from 2.37 to 2.21 times the
XML, because pages are now filled to 90% of their bytes, counting the
key prefix a page stores once, where a split at the end of a page kept
90% of its entries.

Chosen over logging the built pages as images (safe even if a copy were
ever used before its checkpoint, but it writes every page twice) and
over keeping one put per record (no new code path, but the slowest part
of a big import after the indexing itself).
