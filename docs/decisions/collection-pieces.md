# Queries read collections one document at a time

Taken on 22 Dec 2026 by Martin, on a decision card, after the
performance and reliability review of that day.

**The problem.** A query that no index answers needs every document of a
collection. The engine read them all before the query ran and kept them
until it ended (decision `collection-reads`). It is like carrying a whole
shelf to the desk to look at the books one after the other: the desk has
to be as big as the shelf. A query over 1 GB of dictionary XML took
8.5 GB of memory, and four queries over 100 MB at once 3.5 GB.

**The choice.** The engine now takes one book from the shelf, reads it,
and puts it back:

- Before the query runs, the database's thread only lists the documents
  of the collection and pins the snapshot, as for documents named by a
  computed address (decision `late-reads`).
- The evaluator asks for each document when it comes to it, through
  `urdr_xq_exec::LateItems`, and lets go of it when the query holds none
  of its nodes any more. The same goes for documents an index scan found.
- The turns of a `for` loop over a collection still run on several
  threads (decision `query-cores`). Each thread reads the documents of
  its own turns, so decoding now runs side by side too.
- A path over a collection sorts the nodes of one document, hands them
  on, and goes to the next document. An axis step never leaves its
  document and the documents come in document order, so the result is the
  one that sorting everything would give. Each such step holds at most
  one document more.

**What a query cannot tell.** It gives the same items in the same order
as before, on any number of threads:

- *Identity.* A document that is read again after it was let go gets the
  same mark, so `is`, `union` and `generate-id()` see one node. While
  anything holds a node of it, everyone gets the same tree.
- *Order.* The documents stand in document order by address, whichever
  thread reads which first.
- *Moment.* All are read in the snapshot they were listed in. A document
  changed or deleted meanwhile is read as it was.
- *Permissions.* They are checked when the documents are listed, for all
  of them, as before.

**When everything is still read first:**

- in an open transaction, which may change or end between two reads;
- for a query that changes stored documents, which needs the trees it
  read when it ends;
- when the documents have 1 MiB stored or less together, which is less
  work than pinning a snapshot;
- while a compaction waits for the reads that are under way, unless the
  documents would not fit in the query's memory limit;
- for stylesheets, whose wrappers around the documents ask for them all.

**Memory limit.** The documents a query holds at the same time count
toward its memory limit at their stored size, as before; what is new is
that a document let go no longer counts. So a query over a collection
larger than the limit works if it looks at one document at a time, and
stops with `urdr:LIMT0001` at the document that no longer fits if it
holds them, where it was refused before reading. The next step, chosen by
Martin on the same day: such a query puts documents back and reads them
again when it needs them, so it gets slower and does not fail.

**What it costs.**

- *Snapshots are held longer.* A snapshot stays pinned until the query
  has its result, so old versions of documents written meanwhile stay on
  disk that long, as with `late-reads`.
- *A compaction waits for such queries*, not only for reads that are
  under way. Queries that start while it waits are read whole, so it
  cannot wait for ever, and the time limit of queries bounds the wait.
  Compaction is still refused while a query with computed addresses
  runs, as before.
- *The evaluator waits for storage* at each group of documents (512 KiB
  stored or 64 documents). The next ones are fetched together, so a
  collection of small documents costs one job of the database's thread
  for each group.
- *A document may be read twice.* A query that comes back to a document
  it let go reads it again, and then keeps it as long as there is room.
  Five scans of a 100 MB collection in one loop take 5.4 s, where they
  took 3.8 s with everything in memory from the start.
- *The document cache* (decision `document-cache`) keeps what fits of the
  collection, from its first document on, and the rest is read each time.
  Before, a collection larger than the cache pushed out its own
  documents.
- *A loop may fail later than before.* A query that fails at a document
  has worked on the ones before it.

