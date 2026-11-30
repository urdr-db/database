# How Urdr works inside

This is the map of Urdr's implementation, for people who change Urdr
rather than use it. Users want the [user guide](../guide/README.md)
instead. The binding rules (layers and invariants) are in
[`ARCHITECTURE.md`](../../ARCHITECTURE.md). This page explains how the
parts fit together and points to the page that covers each one in
depth. Most of those pages sit in a folder for their area (`storage/`,
`query/`, `xml/`, `security/`), next to the code they describe.

## The parts, bottom to top

Urdr is one Cargo workspace of crates in numbered **layers**. A crate
may use crates in its own layer or a lower one, never a higher one.
Think of a building: the upper floors rest on the lower ones, and the
foundations never depend on the roof. `layers.txt` lists every crate's
layer, and `cargo xtask check-layers` enforces it.

| Layer | What it is | Crates | In depth |
| --- | --- | --- | --- |
| 1 | **Values**: the XQuery data model, XSD types, regular expressions, collations | `urdr-xdm`, `urdr-xsd-types`, `urdr-xsd-regex`, `urdr-collation` | [query/xsd-types](../query/xsd-types.md), [query/dates-and-times](../query/dates-and-times.md), [query/regex](../query/regex.md), [query/collations](../query/collations.md) |
| 2 | **XML text**: reading, writing and validating it | `urdr-xml-parse`, `urdr-xml-serialize`, `urdr-xml-validate` | [xml/parser](../xml/parser.md), [xml/serialization](../xml/serialization.md), [xml/validation](../xml/validation.md) |
| 3 | **Disk**: pages, the write-ahead log, the page cache, platform I/O | `urdr-storage-api`, `urdr-storage-page`, `urdr-storage-mem`, `urdr-wal`, `urdr-bufmgr`, `urdr-io` | [storage/format](../storage/format.md), [storage/page-store](../storage/page-store.md), [storage/wal](../storage/wal.md), [storage/buffer-manager](../storage/buffer-manager.md), [storage/btree](../storage/btree.md), [storage/io](../storage/io.md) |
| 4 | **Database structures**: transactions, stored XML trees, indexes, the catalog | `urdr-txn`, `urdr-nodestore`, `urdr-index`, `urdr-index-vector`, `urdr-fulltext`, `urdr-catalog` | [storage/mvcc](../storage/mvcc.md), [storage/nodestore](../storage/nodestore.md), [storage/indexes](../storage/indexes.md), [storage/fulltext](../storage/fulltext.md) |
| 5 | **Languages**: XQuery and XPath from text to results, updates, XSLT | `urdr-xq-syntax`, `urdr-xq-analyze`, `urdr-xq-plan`, `urdr-xq-exec`, `urdr-xq-functions`, `urdr-xq-update`, `urdr-xslt` | [query/static-analysis](../query/static-analysis.md), [query/evaluation](../query/evaluation.md), [query/update](../query/update.md), [query/full-text](../query/full-text.md), [query/validation](../query/validation.md), [xslt](../xslt.md) |
| 6 | **Engine and security**: databases, sessions and permissions as one embeddable library | `urdr-engine`, `urdr-security` | [engine](../engine.md), [security/authentication](../security/authentication.md), [security/permissions](../security/permissions.md) |
| 7 | **Network and tools**: the protocol, the server, the HTTP API, the Rust client, the shell | `urdr-protocol`, `urdr-server`, `urdr-http-api`, `urdr-client`, `urdr-shell` | [spec/protocol](../../spec/protocol/README.md), [server internals](../server-internals.md), [HTTP API internals](../http-api-internals.md), [server](../server.md), [http-api](../http-api.md), [shell](../shell.md) |
| 8 | **Editor support**: placeholders for a language server and a formatter, and test helpers | `urdr-xq-lsp`, `urdr-xq-fmt`, `urdr-xq-test` | Studio's completions run in the browser today: [Studio's architecture](https://github.com/urdr-db/studio/blob/main/docs/architecture.md) |
| test | **Test harnesses**: conformance runners, crash tests, the simulator, benchmarks | `urdr-qt3-runner`, `urdr-crashtest`, `urdr-sim`, `urdr-difftest`, `urdr-bench`, `urdr-compare` | [testing/](../testing/qt3.md), [benchmarks](../benchmarks.md) |

Outside the Rust workspace, `clients/typescript` is the TypeScript client
and Urðr Studio, the web app, lives in urdr-db/studio
([architecture](https://github.com/urdr-db/studio/blob/main/docs/architecture.md), [design](https://github.com/urdr-db/studio/blob/main/docs/design.md), [running](https://github.com/urdr-db/studio/blob/main/docs/running.md)).

## The path of one query

To see how the layers work together, follow one query from the network
to the disk and back. Say Ada types `//book[@id = 'b2']/title;` in
`urdr shell`, with `\context library books/catalog.xml` set.

1. **The shell sends a frame.** `urdr-shell` hands the query to
   `urdr-client`, which wraps it in an `Execute` message. Messages are
   Protocol Buffers, defined in
   `spec/protocol/proto/urdr/ratatoskr/v1/ratatoskr.proto`, inside a
   small frame header of length, type, flags and request id
   (`urdr-protocol`, `Frame`). The request id lets one connection
   carry many requests at once.
2. **The server reads it.** `urdr-server` accepted the connection
   earlier. TLS 1.3 came first (`tls.rs`), and the ALPN id the client
   offered in the TLS handshake decided which front end it gets: the
   raw protocol for `ratatoskr/1`, HTTP otherwise, with `/ratatoskr`
   upgrading to WebSocket (`websocket.rs`) and everything else going to
   `urdr-http-api`. Then came the login: SCRAM-SHA-256-PLUS
   (`urdr-security`, `scram`), which proves the password without
   sending it and binds the login to this TLS channel. In
   `connection.rs` a reader task decodes frames and starts one task per
   request; a writer task owns the socket and sends frames from a
   bounded queue, so a client that reads slowly slows down only itself.
3. **The engine takes over.** The server talks to the engine through the
   `Backend` trait (`backend.rs`), which `urdr_engine::Engine` implements.
   A `Session` belongs to one user, and every call checks that user's
   grants in `AccessControl` (`urdr-security`, `access`) before it
   touches data.
4. **The query is compiled** (`urdr-engine`, `run.rs`). It is parsed into
   a syntax tree (`urdr-xq-syntax`). Names, types and functions are then
   resolved against the static context (`urdr-xq-analyze`, with
   signatures from `urdr-xq-functions`), and static errors such as
   `err:XPST0017` come from this step. Next it is lowered to a plan of
   operators (`urdr-xq-plan`), and the planner decides where an index
   can answer a step. Here `//book` is answered by the **path index**,
   and `[@id = 'b2']` by the **value index**. `\explain` prints this plan.
5. **The documents are fetched.** Each database lives on a thread of
   its own (`worker.rs`), because a `urdr_txn::Database` stays on one
   thread. The evaluator never waits for storage, so everything the query
   needs is read first, as one job on that thread, in a **snapshot**: a
   fixed point in commit order, so the query sees the database as it was
   when it started, whatever others commit meanwhile
   ([storage/mvcc](../storage/mvcc.md)). The catalog (`urdr-catalog`)
   maps `books/catalog.xml` to a document id. The index scans
   (`urdr-index`) give node ids, and the node store (`urdr-nodestore`)
   reads those nodes, each labelled with an ORDPATH that keeps document
   order. All of these are B+trees in pages. The buffer manager
   (`urdr-bufmgr`) keeps hot pages in memory and reads the rest from the
   page file (`urdr-storage-page`) through `urdr-io`.
6. **The plan runs** (`urdr-xq-exec`) back on the request's own thread,
   over the fetched nodes, so queries on one database evaluate in
   parallel ([engine](../engine.md#how-a-query-runs)).
7. **Results go back.** Each result item is serialized as it is pulled
   (`urdr-xml-serialize`, with the output method the query or client
   asked for) and sent in `ResultChunk` frames of at most 256 KiB, ending
   with `ResultEnd`. The shell prints `<title>Pride and Prejudice</title>`.

An **updating** query, such as `insert node … into …`, follows the same
path. It collects its changes in a pending update list
(`urdr-xq-update`), then saves them all in one transaction. The
write-ahead log (`urdr-wal`) records each change and is synced before
the commit answers, so a crash afterwards loses nothing. Two writers of
one document get `urdr:TXN0001` rather than overwriting each other
([query/update](../query/update.md), [storage/wal](../storage/wal.md)).

## Where the rules and reasons are

- **Rules:** [`ARCHITECTURE.md`](../../ARCHITECTURE.md) for layers and
  invariants; [`CLAUDE.md`](../../CLAUDE.md) for how changes are made.
- **Reasons:** [decision records](../decisions.md), one per choice, with
  the options that were turned down.
- **Plans:** [work packages](../work-packages/), each with its acceptance
  tests.
- **Wire format:** [`spec/protocol`](../../spec/protocol/README.md), the
  normative specification of Ratatoskr.

## Not covered in depth yet

- `urdr-index-vector`, `urdr-xq-lsp` and `urdr-xq-fmt` are empty
  placeholders so far, so there is nothing to describe.
- The Rust client (`urdr-client`) and the TypeScript client
  (`clients/typescript`) are described by their rustdoc and README;
  `cargo doc -p urdr-client --open` shows the Rust one.
