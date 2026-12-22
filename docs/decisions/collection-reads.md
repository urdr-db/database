# How queries read collections

Taken on 20 Nov 2026, for work package P1-34.

The engine reads everything a query needs before it runs, in one snapshot
per database, so the evaluator still never waits for storage. A path that
starts at `fn:collection` or `fn:doc` (named by a literal or an external
variable) and that the path index can answer is looked up across all the
collection's documents; when its last step's first condition compares a
value (`=`, `eq` or `starts-with` with a string), the value index narrows
it further. Only the documents with hits are read. A document function
called any other way reads its documents whole, and the query fails with
`urdr:LIMT0001` before reading if the documents it brings in exceed the
query memory limit (decision 64; the context document is not counted, as
before). Names computed inside the query are not available (`FODC0002`).

Chosen over reading every document up front (slow, and capped by the
memory limit for big collections) and over loading each document as the
evaluator reaches it (low memory and computed names, but the evaluator
would wait for storage and need snapshots held across calls). Partial
reads of the hit documents (decision 61) can follow once the planner can
tell that a query stays inside the found nodes.

Refined on 25 Nov 2026 (performance review, finding R1): a path the query
only counts (`count`, `exists`, `empty`) is counted in the path index and
reads no document, a path it uses only through its first `n` nodes (`[1]`,
`[position() le n]`, `head`, `subsequence`) reads only the first documents
with hits, and a collection it only counts is listed in the catalog, not
read. The same holds for a path under one value condition
(`count(…//entry[@type = "x"])`) when the value index decides every hit.
The answers are the same; see "Counts and first nodes from the index" in
[query/evaluation](../query/evaluation.md).

Updated on 22 Dec 2026 (decision [`collection-pieces`](collection-pieces.md)):
the documents of a collection that a query needs are listed before it
runs and read when it comes to them, unless they are small together.
