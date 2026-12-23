# Documents named by a computed address are read when asked for

Taken on 26 Nov 2026 by Martin, on a decision card, so that stylesheets
written for files, such as the TEI stylesheets, run inside the server.

**Choice.** The engine still reads everything a query or stylesheet names
with a literal or an external variable before it runs (decision
`collection-reads`), and reads ahead more of it:

- `document()` with a literal address, alone or against the module
  itself (`document('../i18n.xml', document(''))`), is resolved against
  the module's base URI when the stylesheet is compiled and becomes
  `fn:doc` with a literal;
- the parameters of a transformation given one value name documents as
  a query's external variables do.

A call of `fn:doc` or `fn:doc-available` whose address is computed is no
longer `FODC0002`: the document is read when the evaluator first asks for
it, with the permissions of the user running it, counted against the
query's memory limit, once per query (the same URI gives the same node).
It is read in the snapshot the documents read before the run came from,
so a query sees each database as of one moment: when the plan has such a
call, each database's snapshot is pinned on its thread until the query
ends, and a database first named late is pinned at its first read. In an
open transaction, the transaction's snapshot is used. Such a plan reads
documents found by index scans whole, so a document read for scan hits
and later named by a computed address is the same, whole, node.

Collections (`fn:collection`, `fn:uri-collection`) are still read only
when named before the run.

**What it costs.** The evaluator, which otherwise never waits for storage,
waits for each document it reads late: one round trip to the database's
thread, with the document read whole and no index narrowing it. A pinned
snapshot keeps the old versions it sees from being reclaimed until the
query ends, and a compaction waits for the end of queries that pinned one
(decision `online-compaction`; before, it was refused). A pin left behind
by a query that failed is dropped after 10 minutes.

**Several at once** (28 Nov 2026, Martin, on two decision cards: "Build
it, database and files" and "Order by address"). Where the turns of a
loop run on several threads (decision `query-cores`), a turn reads the
document it asks for at once, beside the turns before it, so a loop
whose turns each open a document of their own reads and works on them
at the same time. Stored documents and files (`file:`) are read so;
documents fetched from a host (`https:`, `http:`) are still asked for by
one turn after the other, so a host sees a query's requests in one
order and never several at once. For this to give the same on every
number of threads, nothing may depend on which thread reads first:

- **Order by address.** A document read while the query runs stands
  among the trees of the query by its address, not by when it was
  opened: stored documents by database and path, files by URI, byte by
  byte (`dict/c/10.xml` before `dict/c/2.xml`). A union or a path over
  several such documents gives them in that order, whichever was opened
  first; a `for` loop keeps its own order. The XQuery standard leaves
  the order of different documents to the implementation and only asks
  that it is stable. Before, they stood in the order they were first
  opened.
- **One read.** Two turns that ask for the same document get one read
  and the same node; the second waits for the first.
- **One snapshot.** The first read of a database, which takes its
  snapshot for the query, is made by one thread at a time.
- A later call for an address already read, in any turn, is answered
  from the documents the query has read: the same node, and nothing is
  read or checked again.

What it costs: a query on four threads may hold four documents being
read at once, each counted against its memory limit when it is read.
Each read is checked against the user's permissions as before. A turn
that one thread would never have reached, because an earlier turn
fails, may have read its document by then: the read is dropped with
the failed loop, but the document stays read and counted for the rest
of the query, and a database first named by such a turn is pinned from
then. The alternatives were to keep the order of first opening and read
ahead only (the work after a turn opens a new document would still run
one turn at a time), or to keep that order and make every comparison
of nodes of two documents wait inside loops (much more code in node
ordering).

**Alternatives.** Reading ahead more cleverly alone (keeps the rule, but
any truly computed address still fails); fetching on a miss alone (also
waits for documents named plainly); and running again from the start on
each miss, as best-hits-first does (keeps the rule and one snapshot, but
a stylesheet that looks up one document per record would run many times).
