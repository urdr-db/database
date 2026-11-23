# Binary store

Taken on 23 Nov 2026.

Studio projects keep XQuery and XPath files as well as XML (decision
`studio-projects`), and their users asked to save those files into a
database next to the documents they query. The engine and the HTTP API
already store binary resources byte for byte (architecture invariant 7),
but the Ratatoskr protocol's `StoreDocument` stored XML only, so no
protocol client could. Protocol 1.6 closes that gap for every client.

- **A field on `StoreDocument`, not a new request.** `StoreDocument.kind`
  (`RESOURCE_KIND_BINARY`) stores the bytes as a binary resource. Pieces
  (`continued` and `DocumentData`), `mode`, `expected_version` and
  `transaction` then work exactly as for XML, through the same server
  code, so nothing about uploads is written twice. `RetrieveDocument`
  sends binary resources back, and `ResourceDone.kind` says which kind
  it sent.
- **One name space.** A document and a binary resource at the same path
  replace each other, as they already do in the engine and the HTTP API.
- **Gated by version.** A server before 1.6 ignores the new field and
  would parse the bytes as XML, so clients refuse to store a binary
  resource below 1.6. A connection that negotiated an older version gets
  the old answers: `urdr:RES0001` for a binary resource, and no `kind`.
- **In transactions too.** The engine gained a binary store and a read
  of either kind inside an open transaction, so a transaction step may
  be either.
- **No content type.** The protocol stores bytes only. A client that
  needs one (a browser showing an image) can infer it from the name, as
  Studio does; the HTTP API keeps its own `Content-Type` handling.
- **Queries do not see binary resources**, as before.
- **Every tool** (decision `tool-parity`): the Rust client's
  `store_binary_if` and `retrieve`, `urdr shell`'s `\store-binary` (and
  `\get`, which now fetches either kind), and the TypeScript client's
  `storeBinary` and `retrieve`.

The others were a separate `StoreBinary` request, which would repeat the
piece, version and transaction handling of `StoreDocument`, and storing
query files as XML wrapped in an element, which changes the file and
makes it useless to other tools.
