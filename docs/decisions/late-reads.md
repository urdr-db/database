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
query ends, and a database cannot be compacted while one is pinned. A pin
left behind by a query that failed is dropped after 10 minutes.

Where the turns of a loop run on several threads (decision
`query-cores`), the first read of a document is made by the turn one
thread would make it in, which waits for the turns before it. A later
call for the same address, in any turn, is answered from the documents
the query has read, without that wait: the same node, and nothing is
read or checked again.

**Alternatives.** Reading ahead more cleverly alone (keeps the rule, but
any truly computed address still fails); fetching on a miss alone (also
waits for documents named plainly); and running again from the start on
each miss, as best-hits-first does (keeps the rule and one snapshot, but
a stylesheet that looks up one document per record would run many times).
