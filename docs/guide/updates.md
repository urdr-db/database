# Changing documents with queries and transactions

So far a document changed only when you stored a whole new copy of it.
Two newer features let you change data more precisely and more safely.

**Update queries** change stored documents from inside a query. XQuery
Update is the W3C's addition to XQuery for this: `insert node`,
`delete node`, `replace value of node`, `rename node`. Instead of
fetching a document, editing it and storing it back, you say what should
change and the server does it. Think of it as handing a clerk a list of
corrections instead of retyping the whole page yourself.

**Transactions** group several steps so they count as one. Either every
step is saved, or none is. A bank transfer is the usual picture: taking
money from one account and adding it to another must both happen, or
neither. In Urdr a transaction can hold queries (update queries too),
stores, fetches and deletes on one database.

## Update queries

An update query works out all its changes from one consistent view of
the data, then saves them together, or saves nothing if anything fails.
Each changed document is stored as a new version, with its indexes kept
up to date.

```xquery
replace value of node doc('library/books/catalog.xml')//book[@id = 'b1']/price
  with '11.00'
```

The shell says how many documents a query changed, for example
`(1 document changed, saved)`. Over HTTP, every query answer carries the
header `Urdr-Documents-Changed` (`0` for a query that changes nothing).

**Large documents.** An update that finds its nodes by a value an
[index](indexes.md) knows, like the one above, reads and writes only those
places in the document. Changing one entry of a 20 MB file takes a few
milliseconds. Name the document with `doc()`, as above, or start the path
with `//` in the query's context document, and look only inside the nodes
you found. An update that finds them by position
(`//book[500]`), or steps to their parents or neighbours, reads the whole
document first, which takes a second or two for 20 MB. So does one that
finds more than 24 places in the document, and one with
`declare revalidation strict` or `lax`, which checks the whole new
version. Either way only what changed is written, unless that is more than
half of the document. The answer is the same in every case; there is
nothing to set (decisions `edit-reads` and `partial-writes`).

Besides changing nodes, an update query can create, replace, delete and
rename whole stored documents:

| Function | What it does |
| --- | --- |
| `fn:put($node, $uri)` | Stores `$node` as a document at `$uri`, creating or replacing it. |
| `urdr:delete-document($uri)` | Deletes a stored document. |
| `urdr:rename-document($from, $to)` | Moves a document to another name or collection; it keeps its indexes. |

The `urdr` prefix is predeclared (namespace `urn:urdr`). Rules worth
knowing:

- **One database.** All of a query's changes must be in one database,
  otherwise `urdr:TXN0002`. It may still read others.
- **One fate per document.** Naming the same document in two of
  `fn:put`, `urdr:delete-document` and `urdr:rename-document` fails with
  `urdr:UPD0001`.
- **One root element.** Every stored document keeps exactly one, with
  nothing but comments and processing instructions beside it. An update
  that would leave none or two fails with `urdr:DOC0001` and changes
  nothing. To remove a document, use `urdr:delete-document`.
- **Permissions.** It needs `write` on each collection it changes.
- **Write conflicts.** If someone else changed one of its documents
  after the query read it, it fails with `urdr:TXN0001` and changes
  nothing. Running it again is safe.

## Transactions

| Where | Begin | Use it | Save | Throw away |
| --- | --- | --- | --- | --- |
| Shell | `\begin DB` | Queries, `\store`, `\get`, `\delete` on DB run in it; the prompt shows `[txn DB]` | `\commit` | `\rollback` |
| HTTP | `POST /v1/databases/{db}/transactions` answers `{"id": "…"}` | Send the id as header `Urdr-Transaction` on document requests and `POST /v1/query` | `POST /v1/transactions/{id}/commit` | `DELETE /v1/transactions/{id}` |
| TypeScript client | `client.begin(db)` | `query`, `queryJson`, `storeDocument`, `retrieveDocument`, `deleteDocument` on the transaction | `commit()` | `rollback()` |
| Rust client | `client.begin(db)` | queries, stores, retrievals and deletes on the `Transaction` | `commit` | `rollback` |
| Studio | "Begin transaction" in a query tab's … menu | that tab's runs | Commit | Roll back |

```
urdr> \begin library
urdr [txn library]> \delete library books/old.xml
urdr [txn library]> replace value of node doc('library/books/catalog.xml')//book[@id = 'b2']/price with '8.50';
(1 document changed, in the transaction)
urdr [txn library]> \commit
```

Until you commit, nobody else sees the steps; the steps themselves see
each other's changes.

What happens when things go wrong:

- **A step fails before changing anything** (a typo in a query, a
  missing document, a missing permission): the transaction stays open
  and you can carry on.
- **A write conflict** (`urdr:TXN0001`, HTTP `409`): someone else changed
  the same document first. The whole transaction is rolled back; begin
  again and retry.
  Very rarely two transactions that change *different* records get a
  conflict too: a transaction remembers what it locked by a short
  fingerprint of each record (a 64-bit hash with a secret key chosen
  each time the database opens), not by a copy of it, and two
  fingerprints can match by chance. Even two transactions with about
  700,000 changes each, at the same moment, meet that with odds of about
  1 in 40 million, and nobody can make it happen on purpose. Retrying
  works as for any conflict. The fingerprints make large commits much
  cheaper: committing a 104 MB document went from about 0.5 s to 0.1 s
  and used about 90 MB less memory (decision `hashed-write-locks`).
- **Left idle.** A transaction with no step for **five minutes** is
  rolled back, and later steps get `urdr:TXN0003` (HTTP `404`). An
  administrator can change the time with `[limits]
  transaction_idle_time` in `urdr.toml` (see
  [Configuration](configuration.md)).
- **Connection closed.** In the shell and over the Rust and TypeScript
  clients, a transaction belongs to its connection: closing the shell
  rolls it back. HTTP has no connection to close, so there only the idle
  timeout ends a forgotten one.
- **Limits over HTTP.** A user may hold at most **16** open transactions
  at once; one more answers `429` with `urdr:HTTP0010`. Binary files
  (images, PDFs) are steps of a transaction too, as in the shell and
  the clients.

## Saving only if unchanged

A simpler tool for one document at a time: every stored document has a
**version**, an opaque token that changes on every store. A store or
delete can say "only if it is still at the version I read", and fails
with `urdr:RES0004` (HTTP `412`) if someone changed it meanwhile. `\ls`
shows versions; `\store DB PATH FILE VERSION` and `\delete DB PATH
VERSION` take one. Over HTTP the version is the `ETag`, sent back as
`If-Match` (decision `conditional-store`). Studio's editor uses this on
every save.

When you only care whether something is at the path, not which version,
the shell's `\store` and `\store-binary` take `--create` (store only if
nothing is at the path yet) or `--replace` (store only over a document
that is already there). Without either, they create or replace, as
before. Both work inside a transaction too. `--create` over an existing
document fails with `urdr:RES0002` (already exists), and `--replace` on
an empty path with `urdr:RES0001` (not found); nothing is stored:

```
urdr> \store library books/new.xml ./new.xml --create
```

Details: the HTTP reference ([`docs/http-api.md`](../http-api.md#transactions)),
the shell reference ([`docs/shell.md`](../shell.md)) and the protocol
specification ([`spec/protocol`](../../spec/protocol/README.md)).
