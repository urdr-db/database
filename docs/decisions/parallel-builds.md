# Parallel builds

Taken on 21 Nov 2026 by the maintainer, for the performance work after
the first comparison with BaseX and eXist-db (decision
`database-comparison`).

Bulk loads and index builds may use several CPU cores. Each database
still has one thread that owns its storage: it alone reads and writes
pages, the WAL and the buffer manager, so the storage code stays
deterministic under `urdr-sim` (invariant 5). Helper threads take only
work that needs no storage, such as cutting a document's text into
words, on data the database thread hands them. The database thread
takes their results back in document order and writes them exactly as
it would have done the work itself, with the same memory accounting. It
takes each result back a fixed number of documents later (16 in the
full-text build), waiting for it if need be, also when it does all the
work itself. So the database sees the same reads and writes in the same
order whatever the number of threads and however fast they run: what is
stored is byte for byte the same, and a simulated run replays exactly.
The documents in flight bound the extra memory.

A build uses as many threads as the machine runs at once, up to 8, its
own included; `FullTextBuild::threads` sets another number, and one
does everything on the calling thread.

The first user is the full-text build (`FullTextIndex::build`): the
database thread reads each document as stored, helpers decode it, find
its units, read their text and group the words by term, and the
database thread merges each document's terms into the kept postings
while it reads the next documents. XML parsing during an import already
runs on the caller's thread, beside the database thread.

The value index rebuild (`ValueIndex::rebuild`, decision `bulk-import`)
follows through `urdr_index::pipeline::Pipeline`, the same scheme made
reusable, which the full-text build now uses too: the database thread reads each document as stored
(`NodeStore::read_encoded`), and helpers decode it, find its nodes'
paths in a copy of the path summary (`PathTable`) and compute its
entries, which the database thread hands to the sort. The sort sorts
each buffer of entries on several threads too; equal keys keep the
order they came in, so the result does not depend on the threads
either. Name tables and path tables are read after the build's
snapshot: names and paths are never removed and are in place before
any document using them commits, so the tables know every one the
snapshot's documents use.

Range index builds (`RangeIndex::build`) follow too, when the key
evaluator offers evaluators for other threads
(`KeyEvaluator::for_threads`): each helper decodes a document, finds its
target nodes in a copy of the path summary and computes their keys with
its own evaluator. The engine's XQuery evaluator compiles each key
expression again per thread, so the keys are the same. An evaluator that
offers none keeps the build on the database thread.

The build of the indexes a bulk import deferred (decision `bulk-import`)
runs these three as one pipeline since 25 Nov 2026: a helper decodes a
document once and finds its value entries, its words in every full-text
index and its keys in every range index, and the database thread hands
them to the three builders in document order. Building one index on a
collection that holds documents still uses that index's own build.

Chosen over staying on one core (simpler, but the full-text and value
index steps of a load would stay serial) and over helpers that each
take a batch of documents in turn (tried first: it gained nothing,
because the database thread then waited for each batch instead of
reading the next documents meanwhile). The cost: more threads and code,
and some memory for the documents in flight.
