# Track: XQuery Update and multi-step transactions

Today a client can only replace a whole document. This track lets a query change documents in place ("rename every `persName` in this collection", "add a `<note>` to entry 17") with the XQuery Update Facility, and lets a client group several changes so that they all land or none do.

Every change already runs in a `urdr-txn` transaction (P1-10): snapshot isolation, first writer wins, crash-safe commit and rollback. What is missing is above it: a query language that can describe changes, a way to apply them to stored documents without losing node identity (invariant 6), and a way for a client to keep one transaction open across several requests.

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| U-D1 | How clients group several changes into one transaction | Decided by Martin (22 Nov 2026): explicit begin, steps and commit or rollback across requests, like SQL, with an idle timeout that rolls back a transaction nobody uses. Chosen over one request carrying every step (no reading and deciding mid-transaction) and over update queries only (no way to combine saving files with edits) |
| U-D2 | How an update is written to a stored document | Decided by Martin (22 Nov 2026): rewrite the document as a new version that keeps every untouched node's label; rewrite only touched chunks later, if a benchmark shows large documents need it. Chosen over touched chunks now (much more new storage code, riskier review) and over whole documents for ever |
| U-D3 | Whether one transaction may span several databases | Decided by Martin (22 Nov 2026): one database per transaction; touching another fails with an error. Spanning databases would need two-phase commit across their separate logs (decision 38) |
| U-D4 | Whether update queries may create, delete and rename whole documents | Decided by Martin (22 Nov 2026): `fn:put` plus the updating functions `urdr:delete-document` and `urdr:rename-document`, so one query can reorganise files all or nothing. Chosen over `fn:put` alone and over editing existing documents only |
| U-D5 | How storage makes sure a deleted node's label is never reused | Decided by Martin (22 Nov 2026): an inserted node's label ends with the ID of the version that made it (`docs/storage/nodestore.md`, "Carets and stamps"), so later versions cannot make the same label. Chosen over keeping a list of deleted labels with each document (grows with every delete, must be read on every write) and over allowing reuse (an old reference could point at a different node) |
| U-D6 | What happens when one update query names a document in two document operations (`fn:put`, `urdr:delete-document`, `urdr:rename-document`) | Decided by Martin (22 Nov 2026): the query fails with `urdr:UPD0001` and changes nothing; edits inside a document still go along with deleting or renaming it. Chosen over applying such steps in a fixed order, the later one winning. Refusing can be loosened later without breaking queries |
| U-D7 | What happens to a multi-step transaction when one of its steps fails | Decided by Martin (22 Nov 2026): a step that fails before it wrote anything leaves the transaction open; one that fails while writing (a write conflict, an index key error, a full disk) rolls the whole transaction back, as PostgreSQL does. Chosen over undoing only the failed step, which needs savepoints in `urdr-txn` |
| U-D8 | Whether a transaction opened over the wire protocol ends when its connection closes | Decided by Martin (22 Nov 2026): it belongs to its connection and is rolled back when the connection closes, so a lost client holds nothing back; its id means nothing on other connections. Chosen over keeping it open until the idle timeout so a client can reconnect and carry on, where a dead client holds its writes for up to the timeout and the id must stay secret. HTTP has no connection, so its transactions always live until commit, rollback or the idle timeout |
| U-D9 | How an HTTP request says which transaction it belongs to | Decided by Martin (22 Nov 2026): an `Urdr-Transaction` header on the usual document and query routes, carrying an unguessable id bound to the user who began the transaction (`docs/http-api.md`, "Transactions"). Chosen over a `/v1/transactions/{id}/...` prefix on every route, which doubles the routes and puts the id in proxy logs and browser history. A request without the header runs on its own |
| U-D10 | How the Rust and TypeScript clients expose transactions | Decided by Martin (22 Nov 2026): `begin` returns a transaction object, and only calls made on it join the transaction. Chosen over a mode on the client, where a forgotten commit silently pulls later calls in. The shell's `\begin`, `\commit` and `\rollback` are a mode built on the object |
| U-D11 | How far small edits to large documents go beyond U-D2 | Decided by Martin (29 Dec 2026, #633): all four steps, U-07, U-08, U-10 and U-11. A measurement showed U-D2's limit: one attribute of a 20 MB document takes 5 to 7 seconds, or 9 to 11 with a full-text index. Chosen over stopping after the first two, where the edit still reads the whole document |
| U-D12 | How existing databases get the format U-07 needs | Decided by Martin (29 Dec 2026): `urdr upgrade`, once (decision `document-versions`). Chosen over converting each document when it is next changed, where two formats live side by side for good |
| U-D13 | How anyone notices an index that no longer matches its documents | Decided by Martin (29 Dec 2026): tests that compare every index with a rebuilt one after random edits, and a command that checks a database (U-09). Chosen over tests alone, which say nothing about a database in use |

Settled earlier and binding here: snapshot isolation by default (decision 7, invariant 8); readers never block writers (invariant 10); indexes change in the same transaction as the data (invariant 9); Update is an optional feature named in the handshake (invariant 12); every stored document has a version token that changes on every write (decision `conditional-store`).

**Which specification.** XQuery Update Facility 3.0 stayed a W3C Working Group Note (2017); 1.0 is the last Recommendation. Urdr implements the 3.0 Note, as BaseX and Saxon do, because it is 1.0 plus what 3.0 queries need (`updating` annotations on function items, `invoke updating`, `copy ... modify ... return` as "transform with", `fn:put` with parameters). The W3C XQuery Update Test Suite (XQUTS) covers 1.0; a pinned mirror (`LeoWoerteler/XQUTS` on GitHub) is fetched like QT3, since w3.org is not reachable from CI.

## How a write works (all packages)

1. An updating query reads one snapshot and builds a *pending update list* (PUL): the changes it asks for, not yet applied (the XQUF model). Nothing the query reads sees its own changes.
2. At the end of the query, the PUL is checked (`XUDY0015`, `XUDY0016`, `XUDY0017`, `XUDY0024` and the rest) and applied to copies of the touched documents, in memory.
3. Each touched document is written back as a new version in the same `urdr-txn` transaction (U-D2), with its index entries, and gets a new version token. It keeps its ID (U-07). Untouched nodes keep their labels; inserted nodes get careted labels between their neighbours (P1-11).
4. The transaction commits, or with U-D1, stays open for the client's next step.

A write that touches a record an unfinished transaction holds fails at once with a new error code `urdr:TXN0001` (write conflict; safe to retry). Before U-D1 this cannot happen, because each request runs alone on its database's thread.

## Packages

### U-00 Test-suite runner
- **Crate:** `urdr-qt3-runner` (test layer).
- **Do:** fetch XQUTS at a pinned commit; read its catalog; run each test's query (and its state checks, which run follow-up queries on the updated documents) through the evaluator; report like QT3, with the holdout rule.
- **Done when:** the whole catalog loads and a stub run covers every test case without a harness error.

### U-01 Update syntax and static rules
- **Crates:** `urdr-xq-syntax`, `urdr-xq-analyze`.
- **Do:** parse `insert node(s) … (as first|as last)? into|after|before`, `delete node(s)`, `replace (value of)? node … with`, `rename node … as`, `copy … modify … return`, the `updating` function annotation, `%updating` function types, `invoke updating`, `declare revalidation`; only when the Update feature is on, so queries without it keep their meaning (invariant 11). Classify each expression as simple, updating or vacuous and raise `XUST0001`, `XUST0002`, `XUST0003`, `XUST0028`. (`XUST0026`, for revalidation other than `skip`, went once `strict` and `lax` came; decision `update-revalidation`.)
- **Done when:** every XQUTS query either parses and analyzes or fails with its expected static error; the printer round-trips the new syntax; QT3 results do not change.

### U-02 Pending update lists and copy-modify
- **Crates:** `urdr-xq-update`, `urdr-xq-exec`. **Depends on:** U-01.
- **Do:** the update primitives and `upd:mergeUpdates`, `upd:applyUpdates` with its checks, on in-memory trees; `copy … modify … return` (a deep copy that the modify clause may change, all in memory); updating function calls and dynamic `invoke updating`; `fn:put` recorded in the PUL.
- **Done when:** XQUTS reaches 85% of applicable tests on in-memory documents; a property test applies random PULs and compares the tree with a reference implementation that rebuilds the document from scratch.

### U-03 New versions of stored documents
- **Crate:** `urdr-nodestore`. **Depends on:** P1-11. **Review.**
- **Do:** store an edited document as a new version from a tree whose nodes carry their old labels, giving inserted nodes careted labels between their neighbours (U-D2); never reuse a deleted node's label in the same document.
- **Done when:** a property test shows that after random inserts, deletes, renames and replacements, every surviving node keeps its label, byte order of labels equals document order, and the document round-trips canonical-equal (invariant 21); a crash suite shows a crash mid-write leaves the old or the new version, never a mix.
- **Must not touch:** the page format or log record kinds (invariant 3).

### U-04 Update queries on stored documents
- **Crates:** `urdr-catalog`, `urdr-engine`. **Depends on:** U-02, U-03.
- **Do:** run an updating query in one write transaction on its database's thread; apply its PUL to the stored documents it targets; update the path, value, range and full-text indexes in the same transaction (invariant 9); give each changed document a new version token; check `write` on each touched collection in the access path (invariant 14); `fn:put` to database URIs (decision `collection-uris`) and the document functions of U-D4; `urdr:TXN0001` for write conflicts. Updating queries need the Update feature, are refused in read-only places (index key expressions, `EXPLAIN` runs nothing) and report how many documents they changed.
- **Done when:** engine tests show an update query changes exactly the targeted nodes, keeps the other nodes' labels, keeps every index equal to a full rebuild, changes the version token, rolls back completely when any part fails, and is refused without `write`; a crash suite crashes at random moments of update queries and finds each one wholly applied or wholly absent.

### U-05 Multi-step transactions in the engine
- **Crate:** `urdr-engine`. **Depends on:** U-04, U-D1, U-D3.
- **Do:** `Session::begin(database)` returns a transaction handle with the same store, delete, retrieve and query calls as a session, plus `commit` and `rollback`. Each step runs as a job on the database's thread; the `urdr-txn` transaction lives there between steps. Every step sees the transaction's own earlier changes. An idle timeout rolls back a transaction nobody touched for a while, so a lost client cannot hold back garbage collection, compaction or backups for ever.
- **Done when:** engine tests show all-or-nothing commit and rollback, reading one's own writes, snapshot isolation between two open transactions, `urdr:TXN0001` for the second writer of a record, rollback on timeout and on drop; a crash suite shows committed transactions survive and open ones vanish; the Elle-style checker of P1-10 runs over multi-step transactions.

### U-06 Transactions over the wire
- **Crates:** `urdr-protocol`, `urdr-server`, `urdr-http-api`, `urdr-client`, `urdr-shell`; `clients/typescript`. **Depends on:** U-05. **Review** (`spec/protocol`).
- **Do:** transaction messages in the reserved frame range 32–47 (spec first, in its own pull request); a transaction id on store, delete, retrieve and `Execute`; the HTTP API's equivalent; `\begin`, `\commit` and `\rollback` in the shell; the same in both clients; the handshake reports the Update feature.
- **Done when:** the shared scenario suite runs an update query and a multi-step transaction through each interface, including a rollback and a write conflict.

### U-07 Documents that keep their ID
- **Crates:** `urdr-catalog`, `urdr-nodestore`, `urdr-engine`. **Depends on:** U-04. **Review.**
- **Do:** give a document's catalog entry a version beside its ID; an update query keeps the ID and changes the version (decision `document-versions`); everything that tells contents apart uses the version; data format 2 with its upgrade step, for `urdr upgrade` and for a restored backup.
- **Done when:** random edits stored in place pass the property and crash tests of U-03; engine tests show that after an update query the document cache, the schema cache, every index and the conditional stores see the new content; a database and a backup written by 0.3.1 are upgraded, keep their contents and version tokens, and take edits.
- **Must not touch:** the page format or log record kinds (invariant 3); the wire protocol.

### U-08 Small edits write only what changed
- **Crates:** `urdr-nodestore`, `urdr-index`, `urdr-fulltext`, `urdr-catalog`. **Depends on:** U-07, U-09. **Review.**
- **Do:** compare an edited document with the stored one; rewrite only the chunks whose records changed, splitting and merging them as they grow and shrink; add and remove only the path, value, range and full-text entries that changed; write the document whole, as before, when more of it changed than a measured share.
- **Done when:** after random edits every index equals a rebuilt one and the document reads back the same; a crash suite finds the old version or the new one; reading a document after 100,000 edits is no more than 10% slower than reading it freshly stored; `docs/benchmarks.md` has the edit times before and after.
- **Must not touch:** the page format or log record kinds; the wire protocol.
- **State:** done (decision `partial-writes`). A change that may alter a unit's words redid the document's full-text entries whole, until U-11.

### U-09 A check of a database's indexes
- **Crates:** `urdr-catalog`, `urdr-engine`, `urdr-protocol`, `urdr-client`, `urdr-shell`; `clients/typescript`. **Depends on:** U-07. **Review** (`spec/protocol`).
- **Do:** a command that reads every document of a database, works out the index entries it should have, compares them with those stored, and reports what is missing or left over (U-D13); in one snapshot, beside other work.
- **Done when:** it finds nothing in databases made by every kind of write, and finds each kind of damage a test makes by hand; it needs `manage`.
- **Must not touch:** what it checks: it repairs nothing.
- **State:** done (decision `index-check`): `CheckIndexes` in protocol 1.21, `urdr check`, `\check`, both clients. Studio's part is follow-up work in urdr-db/studio.

### U-10 Small edits read only what they need
- **Crates:** `urdr-engine`, `urdr-xq-update`, `urdr-nodestore`. **Depends on:** U-08. **Review.**
- **Do:** let an update query whose targets an index finds read only the parts of the document it changes, and save them against the version it read.
- **Done when:** for random documents and updates the result equals that of reading the whole document, and updates that need the rest of the document still read it.
- **State:** done (decision `edit-reads`), also in `urdr-index` and `urdr-catalog`, which say how much of a document an edit needs for the indexes. A context document is read in part since decision `context-reads`.

### U-11 Unit numbers that stay
- **Crates:** `urdr-fulltext`, `urdr-catalog`. **Depends on:** U-08. **Review.**
- **Do:** number a document's full-text units so that inserting or deleting one leaves the others' postings alone.
- **Done when:** the U-08 tests pass for edits that insert and delete units, and such an edit writes only its own unit's postings.
- **State:** done (decision `unit-numbers`), also in `urdr-fulltext-core` and `urdr-index`.
