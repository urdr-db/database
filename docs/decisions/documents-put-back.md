# A query puts documents back when it holds too many

Taken on 22 Dec 2026 by Martin, on a decision card. It follows decision
`collection-pieces`, by which a query reads a collection one document at
a time.

**The problem.** A query that sorts, groups or returns the documents of a
collection holds all of them at the same time. Such a query was stopped
with `urdr:LIMT0001` when their stored sizes went over its memory limit.
And since a document takes four to eight times its stored size in memory,
a query within a limit of 2 GiB could take 8 GB and more, which no limit
saw.

**The choice.** Think of a small desk: when it is full, you put books
back on the shelf and fetch them again when you need them. A query does
the same with its documents:

- Documents of collections now count at the size of their trees.
- While the ones a query holds take less than three quarters of its
  memory limit, it holds them as before.
- A document that comes after that goes on the *shelf*. The query gets a
  stand-in that knows which document it is and nothing of its content
  (`urdr-engine`, `shelf.rs`). Whoever looks at a node of it reads the
  document back. The shelf keeps the documents used last, up to the last
  quarter of the limit.
- The trees also count in the memory all queries share (decision
  `query-memory-budget`), but take nothing of its last quarter. When the
  others use too much, a query puts documents back earlier, and small
  queries still find room.

So a large sort or grouping gets slower and does not fail, and does not
take the server's memory.

**What stays the same.** The answers, on any number of threads: a
document that is read back is the same tree, with the same nodes, in the
same place in document order, from the same snapshot.

**When a query is still refused:** when a single document is larger, as
stored, than its limit; when the items it collects are too many, as
before; and in an open transaction, for updating queries and for
stylesheets, which still read everything first and count stored sizes.

**What it costs.**

- *Time.* Sorting the 5,827 documents of a 1 GB dictionary by a value
  takes 29 s where it took 23 s with everything in memory, since each
  document is read twice. The peak of the whole server is 3.3 GB instead
  of 8.5 GB, and 1.4 GB in the same time with a limit of 512 MiB. A query
  that jumps back and forth between many documents reads them again and
  again, and may run into its time limit.
- *The result reads documents too.* A result is written out as the client
  asks for it. If the query put documents back, its snapshot stays pinned
  until the result was read, and a compaction waits for that. A result
  nobody has read from for five minutes loses its snapshot.
- *A result may end with an error.* If a document cannot be read back,
  because the disk fails, the database was dropped or the result waited
  too long, the query or its result ends with that error. It never goes
  on with a document that is missing something, and a query changes no
  file with the File functions after that.

**Alternatives.** Stopping such queries at the real size of their trees
keeps the memory in check, but refuses queries that ran until now.
Leaving the count as it was refuses nothing, but a few large queries can
still take all of the server's memory.
