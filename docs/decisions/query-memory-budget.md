# Parsed XML counts at its tree's size, and all queries share a memory budget

Taken on 28 Nov 2026 by Martin, on four cards: D1 of the production-readiness audit, then three on how to build it. It closes blocker B1 of that audit.

**The problem.** A query's memory limit (`query_memory`, decision 64) counted a document that `fn:doc` read from a file at the file's size, and XML sent in a query variable not at all. A tree in memory is several times as large as its text, so a 100 MB file took about 620 MB but counted as 100 MB. And each query was limited only on its own: 16 queries at once, each under its limit, took 7.9 GB of a 15 GB machine. Any logged-in user, even a read-only one, could run the server out of memory.

Martin chose **"Count the real tree size, and add a server-wide memory budget"**:

- **Real size.** Every XML tree a query parses counts against its limit at the tree's own size (`Tree::heap_bytes`: its node table, values, names and namespaces) for as long as the tree lives. That covers `fn:doc` and `fn:collection` of files and web addresses, `fn:parse-xml`, `fn:parse-xml-fragment`, `fn:json-to-xml`, XML query variables, XSLT parameters, and a source sent as text to a transformation. While a tree is being parsed, the query counts an estimate instead: five times the text (`urdr_xq_exec::PARSE_FACTOR`), a quarter more for a file read in parts side by side (PR 823), plus the file itself. This is counted before the file is read, so a file whose tree cannot fit is never read. The text of a request's variables counts too, while the request runs.
- **A budget for all queries.** All queries and transformations together may hold at most `[limits] query_memory_total` (`--max-query-memory-total`), counted as each counts against its own limit. A query that needs memory when the others hold all of it stops with **`urdr:LIMT0005`**, a new code that says the server is busy. Unlike `urdr:LIMT0001`, the query itself may fit, so sending it again later is safe and nothing was changed. The HTTP API answers it with `503`.
- **Fail, not wait.** Martin chose that a query fails straight away rather than waits for memory. A query that hits the budget is already half done and holding memory, so queries that wait could wait for each other forever.
- **Defaults.** `query_memory` goes from 1 GiB to 2 GiB, so files of about 280 MB still fit in one query. `query_memory_total` is half the memory the server may use: the machine's, or its container's limit when that is lower (Linux control groups v1 and v2). Where that cannot be read (macOS and Windows for now), it is 8 GiB. The server logs both at startup, and warns when the budget is smaller than one query's limit. `0` turns either off.

## How the budget is counted

A query does not ask the shared count for every item it holds. Each of its threads takes room in steps of 1 MiB (or a 256th of a small budget) and keeps up to two steps more than it holds. So threads seldom touch the shared count, and the budget can look fuller than the queries are, by at most two steps for each thread of each query. A tree a query makes keeps its count with it, so a tree that outlives the query (in a result being sent) is counted until it is dropped.

## Measured

On a 4-core machine with 15 GB (so a budget of 7.5 GiB), with a 100 MB file of records and the audit's query, `count(doc(...)//rec[v mod 3 = 0])`, all sent at once. Peak is the server's resident memory:

| Test | Before (audit) | After |
| --- | --- | --- |
| 8 `doc()` queries, 200 MiB limit | 3.8 GB, the limit not applied | 32 MB; all 8 refused with `LIMT0001` before reading the file |
| 1 `doc()` query, defaults | 620 MB | 655 MB; ran |
| 8 `doc()` queries, defaults | — | 3.4 GB; all 8 ran |
| 16 `doc()` queries, defaults | 7.9 GB | 4.5 GB; 11 ran, 5 got `LIMT0005` |
| 8 and 16 `doc()` queries, 3 GiB budget | — | 1.9 GB; 4 ran, the others got `LIMT0005` |
| 8 queries with the file as an XML variable | not counted at all | 4.3 GB; all 8 ran |
| 16 queries with the file as an XML variable | not counted at all | 7.3 GB; 14 ran, 2 got `LIMT0005` |

Turning the budget off made no measurable difference to the speed of a query that holds millions of items (3.2 to 3.5 s either way).

## What is still not counted

- The bytes of a request on its way in, before the query starts: those are bounded by `upload_buffer` and `document_size` (audit S4). That is why 16 XML variables of 100 MB came closer to the budget than 16 files did: the server holds each request's body once more while it decodes it.
- Stored documents are counted as before, at their stored size.
- The table of IDs a tree builds for `fn:id`, and what the memory allocator keeps beside each block.

The counts are estimates. They are there to keep the server up, not to measure every byte.

## Options not taken

- **Count the real size only.** A smaller change, but 16 queries at 1 GiB each could still take 16 GB together.
- **Leave it and document it.** Any logged-in user could still bring the server down.
- **Wait for memory** instead of failing: see above.
- **A fixed default budget** (8 GiB everywhere), or **4 times `query_memory`**: neither fits both small and large machines.
- **Count every byte as the tree builder allocates it.** Exact, but it would put a check into the parser's innermost loop and across its threads. For the 100 MB file, the estimate while it was read (725 MB) was about 15% above what the process used (633 MB), and the tree's own size after it (368 MB) close to what stayed in use.

## Risks

- **Queries that ran before can fail now.** One over a file larger than about 280 MB fails with `urdr:LIMT0001` at the new default. Raise `query_memory` (and the machine's memory) for larger files.
- **A busy server refuses queries.** That is the point, but clients that treated every error as final should retry `urdr:LIMT0005` after a pause.
- **A very small budget** set by hand can refuse almost every query. The server warns at startup when it is smaller than one query's limit.
