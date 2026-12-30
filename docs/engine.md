# The engine (`urdr-engine`)

`urdr-engine` is Urdr as a library: everything the server does, minus the
network. It opens databases, checks permissions, runs queries, updates,
stylesheets and schema checks, and keeps transactions, backups and
imports in order. The server (`urdr-server`) and the HTTP API
(`urdr-http-api`) are thin layers that turn network messages into
engine calls; a Rust program can embed the engine and make the same
calls directly. It sits in layer 6, above storage and the query
languages and below the network (see [the internals map](internals/README.md)).

Its API is unstable until 1.0 (architecture invariant 20). The rustdoc,
`cargo doc -p urdr-engine --open`, documents each type; this page explains
how the pieces fit.

## Engine, sessions and permissions

```rust
let engine = Engine::open(dir, Arc::new(access))?;   // the data directory's databases/
let session = engine.session("ada");                  // one user
session.execute(&request)?;                           // checked against ada's grants
```

- **`Engine`** owns the root folder of databases and the shared state:
  the open databases, the users and grants (`AccessControl` from
  `urdr-security`), the sandbox, query limits, the implicit timezone,
  schema sites and the backups folder. Builder methods set each
  (`with_sandbox`, `with_limits`, `with_backups`, `with_schema_sites`,
  and so on). The server builds one `Engine` from its configuration.
- **`Session`** is the engine seen by one user. Every method checks that
  user's grants before it touches data (architecture invariant 14), and
  a refusal is `urdr:PERM0001`. A session is cheap: the server makes one
  per login.
- **Errors** are `EngineError`, always with a W3C or Urdr code
  (invariant 13); `error.rs` maps the lower layers' errors onto them.

## One thread per database

The storage layer's `urdr_txn::Database` is neither `Send` nor `Sync`: it
must stay on one thread. So each open database gets a **worker thread**
of its own (`worker.rs`). Callers on other threads send it jobs over a
channel and wait for the answer. The worker runs one job at a time,
start to finish. It has the stack the server gives its query threads,
16 MiB, and says so to the query evaluator: the key expressions of
range indexes are evaluated on it as documents are stored
([indexes](storage/indexes.md)).

Think of it as one librarian per archive room. Anyone may queue at the
door, but only the librarian walks the shelves. That sounds slow, but the
expensive parts of most requests happen outside the room. Parsing a
document to store, compiling a query and serializing results are done
by the caller before or after its job, so many callers in parallel keep
the worker busy with storage work only.

Reading works the same way (decision `caller-thread-decode`,
`doc_reads.rs`). Documents are stored as compressed chunks, and turning
them back into a tree is most of the work of a read. The librarian only
hands the chunks over as stored, and each reader unwraps their own: the
worker fetches, the caller's thread decompresses and decodes. A read of
many documents, or of a big one, is handed over a batch at a time (about
256 KiB of chunks, or a millisecond's worth when pages come from disk),
one job per batch, so that other callers get their turn in between. The
read's snapshot stays on the worker between its batches, in
`OpenDocReads`, so all batches see the same documents. A read that fits
in one batch is one job, and so is every read inside an open
transaction.

Between jobs the worker also does upkeep:

| What | When |
| --- | --- |
| Collect old versions of changed records | A piece after every job while there are some, for a quarter of the time other jobs took since the last piece ([MVCC](storage/mvcc.md#garbage-collection)) |
| Checkpoint (write cached pages and trim the log) | Begins after a job once 256 MiB were logged since the last one began, and after 30 s idle following a change. It goes on whenever a job waits for the disk, and between jobs; only when much is logged meanwhile do jobs wait for it (decision `checkpoints-beside-jobs`) |
| Build value indexes a bulk import deferred | After 5 minutes idle, and when the database opens |
| Roll back transactions left open | After their idle timeout (5 minutes by default) |
| Put a compaction's copy in place, when its thread asks | At a moment without open transactions, streamed transformations, running backups or checkpoints, queries that keep a snapshot and reads between two batches: reads the last changes for the copy, closes the database and opens it again on the copy. After five seconds of waiting, reads that start are fetched in one job each; after ten minutes the compaction gives up (decision `online-compaction`) |
| Read the next piece of a copy for a backup or a compaction, or what changed since a compaction began | When its thread asks for it: in one job, a quarter of the time other jobs took since the last piece, from 2 ms to 250 ms (decision `copy-in-pieces`) |
| Read the next piece of an index check | When its thread asks for it, as long as a piece of a copy; its thread compares meanwhile. The check keeps a snapshot, so a compaction waits for it. One check runs at a time in the whole server (decision `index-check`) |
| Drop document reads left open | After 5 minutes without a request for the next batch |

`resources.rs` keeps the map of open workers. Its lock is held only while
a database is created, opened or dropped, never while a job runs.

## How a query runs

`run.rs` turns a `QueryRequest` into result items:

1. **Analyze and plan**: parse (`urdr-xq-syntax`),
   resolve names and types (`urdr-xq-analyze`), lower to a plan and pick
   indexes (`urdr-xq-plan`). See [query/evaluation](query/evaluation.md).
2. **Gather documents** (`available.rs`). What a query reads is fetched
   first, in one snapshot per database, or, for more than 1 MiB stored,
   listed first and read when the evaluator comes to it (`pieces.rs`, see
   below). The plan is searched for `doc()`, `collection()` and
   `uri-collection()` calls with literal or external-variable arguments.
   Index scans that start at such a call are answered from the path and
   value indexes, and only documents with hits are read. When the query
   provably looks only inside those hits, only the hit subtrees and their
   ancestors are read (decision `partial-reads`). A query that changes
   stored nodes in place reads the nodes beside the hits too, since the
   new version is built from the tree it read (decision `edit-reads`).
   The context document is read in part too when the query looks at it
   only through index scans (decision `context-reads`).
   Everything else is read whole. The documents a query holds at the same time must fit in its
   memory limit (`urdr:LIMT0001` otherwise). The worker finds the documents and fetches their chunks;
   the caller's thread decodes them (`doc_reads.rs`).
   A scan the query only counts (`count`, `exists`, `empty`), alone or
   under a value condition the value index decides
   (`count(…//entry[@type = "x"])`), is counted in the index and reads
   no document, a scan it uses only through
   its first `n` nodes (`[1]`, `[position() le n]`, `head`,
   `subsequence`) reads only the first documents with hits, and a
   collection it only counts is listed, not read (`counted.rs`; see
   "Counts and first nodes from the index" in
   [query/evaluation](query/evaluation.md)).
   Documents that are only listed (decision `collection-pieces`) are
   fetched in groups of 512 KiB or 64 documents, decoded by the thread of
   the query that asks for them, and dropped when nothing holds a node of
   them. A snapshot stays pinned for them until the query has its result.
   When a query holds more than its memory limit has room for, further
   documents are only stand-ins that read themselves back when a node is
   looked at (`shelf.rs`, decision `documents-put-back`).
   Open transactions and updating queries read everything first.
3. **Top-N shortcut** (`topn.rs`). For the exact shape
   `(for $x in SCAN order by string($x) return $x)[position() le N]`,
   the engine sorts index hits by their stored string values and hands
   the evaluator only the first N.
4. **Evaluate** (`urdr-xq-exec`) on the caller's thread, over the
   documents gathered in step 2, and **serialize each item** as the
   caller pulls it, so results stream out under the result-size limit.

Only the lookups and the fetching of step 2 are jobs on the database's
worker, one job for a small read and one per batch for a big one; the
rest runs on the caller's thread, so queries on one database decode
their documents and evaluate in parallel.

External variables arrive as protocol `Value`s and become XDM items in
`vars.rs`.

## Updates and transactions

- **Update queries** (`update.rs`). An updating query reads one snapshot
  and builds its pending update list like any query (`urdr-xq-update`).
  Each document it changes becomes a new version, keeping the node
  labels of the version it read. All are written in one transaction on
  the worker. If any changed since the snapshot, the write is refused
  with `urdr:TXN0001`, and nothing is saved. This is optimistic
  concurrency: the query runs beside other work and is checked only when
  it saves.
- **Open transactions** (`transaction.rs`, `txns.rs`). `Session::begin`
  starts a transaction that lives between requests. Its `urdr_txn::Txn`
  stays on the worker in `OpenTxns`, by id, and each step is a job that
  finds it there. A step that fails before writing leaves it open; one
  that fails while writing rolls it all back, because half a step cannot
  be undone. See [the user guide](guide/updates.md) and
  [storage/mvcc](storage/mvcc.md).

## Other services

| Module | What it does | Decision |
| --- | --- | --- |
| `import.rs`, `bulk.rs` | Imports files and folders; a large import defers each collection's value, full-text and range indexes and builds them once at the end | 65, `bulk-import` |
| `compact.rs` | Compaction on request and after large imports | 77, `compaction-schedule` |
| `check.rs` | Comparing a database's indexes with its documents on request | `index-check` |
| `copies.rs` | Reading a database a piece at a time for a backup, between other jobs | `copy-in-pieces` |
| `turns.rs` | How long the pieces of such work take, and collecting old versions in pieces | `copy-in-pieces` |
| `backup.rs` | Backups under `<backups>/<database>/<id>/`, made under a `~` name and renamed once durable, and restores into new databases | `database-backup` |
| `format.rs` | The data-format version each database records in the tree `urdr.format`; opening another version is `urdr:STOR0002`; `Engine::upgrade` backs up and then runs each upgrade step as a compaction | `format-upgrade` |
| `keys.rs`, `index_list.rs`, `fulltext.rs` | Declared range indexes (key expressions run by the evaluator), index listings, full-text index definitions | 51, 56, `list-indexes` |
| `transform.rs` | XSLT over stored documents (`urdr-xslt`); a stylesheet's base URI is `urdr:/database/path`, so imports resolve inside the database | `transform-request` |
| `doc_reads.rs` | Reads of stored documents for queries and retrievals: the worker fetches chunks as stored, a batch per job, and the caller's thread decodes them | `caller-thread-decode` |
| `stored_stream.rs` | Streamed reads of stored documents for transforms whose initial mode is streamable: the snapshot and chunk cursor stay on the database's thread, and the transform reads 64 chunks per call | `xslt-streaming-executor` |
| `validation.rs`, `outline.rs` | The `Validate` and `DescribeSchema` requests; the checking rules themselves are `urdr_xml_validate::check`, shared with Studio | `validate-request`, `describe-schema`, `offline-validation` |
| `schemas.rs`, `fetch.rs`, `schema_store.rs` | Where schemas come from: stored documents, or web copies kept in `#schemas/` | `schema-sources` |
| `names.rs` | Rules for database, collection and document names | 39 |

### Schema downloads, in a little more detail

Downloading from the web is the one place the engine reaches outside the
data directory, so its safety checks sit in one short path (`fetch.rs`).
The engine has its own small HTTP/1.1 client rather than a general one,
so that every check is visible:

- every address, the first and each redirect, must be `https:` on a site
  the administrator listed (`SchemaSites::check`);
- the host name is resolved once, every address it gives must be public
  (no loopback, private or link-local), and the connection goes to one
  of those checked addresses, never to the name again, so a DNS answer
  cannot change between check and connect;
- TLS comes from the embedding program through the `SchemaTls` trait, so
  the engine links no TLS library itself (the server passes rustls with
  the system roots);
- the whole download has a time limit and a size limit, and compressed
  answers are refused so the limit counts what is kept.

A download is kept in `#schemas/` under the engine root, one file per
copy plus `index.json`. Each file is written under a temporary name and
renamed, so a crash leaves the old copy or the new one. The `#` keeps the
folder from ever being taken for a database directory. Only an
administrator's refresh downloads a schema again.
