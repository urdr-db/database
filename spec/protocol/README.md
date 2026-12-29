# Ratatoskr wire protocol, version 1.21

Status: **draft for maintainer review** (work package P0-19). Nothing here is stable until the maintainer approves it.

Licensed under Apache-2.0 (see `spec/LICENSE`) so that anyone can implement a client.

Contents of this directory:

| Path | What it is |
| --- | --- |
| `README.md` | This specification: transport, framing, message flow, errors, versioning |
| `schema-format.md` | Why message bodies use Protocol Buffers, with the options that were weighed |
| `proto/urdr/ratatoskr/v1/ratatoskr.proto` | The normative message schema |
| `test-vectors/v1.json` | Shared test vectors: every conforming codec must produce and accept these exact bytes |

The key words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Transport

- TCP with mandatory TLS 1.3, default port **7878**, ALPN protocol id `ratatoskr/1`.
- WebSocket for browsers, on the same port (see below).
- Plaintext TCP only on a loopback address and only when the server is explicitly configured for it.

### WebSocket

Browsers cannot open raw TLS connections, so the server also accepts WebSocket (RFC 6455) on the same port. The TLS handshake tells the two apart by ALPN:

- `ratatoskr/1`: the raw protocol. Frames follow directly on the TLS stream.
- `http/1.1`, or no ALPN at all: HTTP/1.1. The server MUST NOT select `h2`. A client starts WebSocket with a `GET /ratatoskr` upgrade request that asks for subprotocol `ratatoskr.v1` in `Sec-WebSocket-Protocol`. The server answers `101 Switching Protocols` with that subprotocol. It answers `426 Upgrade Required` to a `GET /ratatoskr` that is not a WebSocket upgrade or does not ask for `ratatoskr.v1`, and `404 Not Found` to other paths.

After the upgrade:

- Each binary WebSocket message carries exactly one frame, including its length prefix, byte for byte as on TCP. A message that holds less or more than one whole frame, and any text message, is malformed (`urdr:PROT0002`, fatal). The frame size limits of §2 apply to the frame in the message (`urdr:PROT0004`).
- The session is the same as on TCP, starting with `Hello` (§3). A browser cannot reach TLS keying material, so it logs in with `SCRAM-SHA-256` without channel binding. The server MUST offer it on WebSocket connections.
- Before `Ready`, the 64 KiB limit applies to the frame in each message as on TCP (§2), and the server stops reading once the client has sent more than the handshake can need.
- `Goodbye` ends the session as on TCP. Closing the WebSocket ends it too, and cancels requests still in flight.
- WebSocket ping and pong are answered by the transport and are not part of the protocol.

A browser sends an `Origin` header with every upgrade request. The server MUST refuse an upgrade whose `Origin` is neither its own origin (`https://` followed by the request's `Host`) nor one the administrator listed, answering `403 Forbidden`, and MUST refuse one with more than one `Origin` header. An upgrade without `Origin` comes from a client that is not a browser page and is accepted. Logging in needs the password on every connection and no cookie or other ambient credential is used, so another site's page could not act as a logged-in user anyway; the check keeps other sites' pages from trying passwords from a visitor's browser or reaching a server only that browser can reach (decision `websocket-origin`).

## 2. Frames

Every message travels in one frame. All integers in the header are big-endian.

| Offset | Field | Size | Meaning |
| --- | --- | --- | --- |
| 0 | length | u32 | Bytes that follow this field: `6 + payload length` |
| 4 | type | u8 | Which message the payload holds (`FrameType` in the schema) |
| 5 | flags | u8 | Reserved. MUST be 0 in 1.x; a receiver MUST reject a frame with any flag set |
| 6 | request id | u32 | 0 for session frames; otherwise correlates a request with its responses |
| 10 | payload | length - 6 | The message body, encoded as the Protocol Buffers message for `type` |

Frame types:

| Type | Message | Direction | Request id |
| --- | --- | --- | --- |
| 1 | `Hello` | client → server | 0 |
| 2 | `Welcome` | server → client | 0 |
| 3 | `AuthStart` | client → server | 0 |
| 4 | `AuthChallenge` | server → client | 0 |
| 5 | `AuthResponse` | client → server | 0 |
| 6 | `Ready` | server → client | 0 |
| 7 | `Goodbye` | either | 0 |
| 16 | `Execute` | client → server | client-chosen, non-zero |
| 17 | `ResultChunk` | server → client | that of the `Execute` |
| 18 | `ResultEnd` | server → client | that of the `Execute` |
| 19 | `Cancel` | client → server | that of the request to cancel |
| 20 | `Transform` | client → server | client-chosen, non-zero |
| 21 | `TransformOutput` | server → client | that of the `Transform` |
| 22 | `TransformMessage` | server → client, from 1.12 | that of the `Transform` |
| 32 | `Begin` | client → server, from 1.2 | client-chosen, non-zero |
| 33 | `TransactionBegun` | server → client, from 1.2 | that of the `Begin` |
| 34 | `Commit` | client → server, from 1.2 | client-chosen, non-zero |
| 35 | `Rollback` | client → server, from 1.2 | client-chosen, non-zero |
| 48 | `CreateDatabase` | client → server | client-chosen, non-zero |
| 49 | `DropDatabase` | client → server | client-chosen, non-zero |
| 50 | `CreateCollection` | client → server | client-chosen, non-zero |
| 51 | `DropCollection` | client → server | client-chosen, non-zero |
| 52 | `StoreDocument` | client → server | client-chosen, non-zero |
| 53 | `RetrieveDocument` | client → server | client-chosen, non-zero |
| 54 | `DeleteDocument` | client → server | client-chosen, non-zero |
| 55 | `DocumentData` | either | that of the `StoreDocument`, `RetrieveDocument` or `Validate` |
| 56 | `ResourceDone` | server → client | that of the resource request |
| 57 | `CompactDatabase` | client → server | client-chosen, non-zero |
| 58 | `DatabaseCompacted` | server → client | that of the `CompactDatabase` |
| 59 | `CreateFullTextIndex` | client → server | client-chosen, non-zero |
| 60 | `DropFullTextIndex` | client → server | client-chosen, non-zero |
| 61 | `ListDatabases` | client → server | client-chosen, non-zero |
| 62 | `ListCollection` | client → server | client-chosen, non-zero |
| 63 | `ResourceList` | server → client | that of the `ListDatabases` or `ListCollection` |
| 64 | `CreateUser` | client → server | client-chosen, non-zero |
| 65 | `DropUser` | client → server | client-chosen, non-zero |
| 66 | `SetCredential` | client → server | client-chosen, non-zero |
| 67 | `CreateRole` | client → server | client-chosen, non-zero |
| 68 | `DropRole` | client → server | client-chosen, non-zero |
| 69 | `AddRole` | client → server | client-chosen, non-zero |
| 70 | `RemoveRole` | client → server | client-chosen, non-zero |
| 71 | `Grant` | client → server | client-chosen, non-zero |
| 72 | `Revoke` | client → server | client-chosen, non-zero |
| 73 | `ListUsers` | client → server | client-chosen, non-zero |
| 74 | `UserList` | server → client | that of the `ListUsers` |
| 75 | `ListRoles` | client → server | client-chosen, non-zero |
| 76 | `RoleList` | server → client | that of the `ListRoles` |
| 77 | `BackupDatabase` | client → server | client-chosen, non-zero |
| 78 | `DatabaseBackedUp` | server → client | that of the `BackupDatabase` |
| 79 | `ListBackups` | client → server | client-chosen, non-zero |
| 80 | `BackupList` | server → client | that of the `ListBackups` |
| 81 | `RestoreDatabase` | client → server | client-chosen, non-zero |
| 82 | `DeleteBackup` | client → server | client-chosen, non-zero |
| 83 | `DeferValueIndex` | client → server | client-chosen, non-zero |
| 84 | `BuildValueIndexes` | client → server | client-chosen, non-zero |
| 85 | `ShowPrivileges` | client → server | client-chosen, non-zero |
| 86 | `Privileges` | server → client | that of the `ShowPrivileges` |
| 87 | `ListIndexes` | client → server | client-chosen, non-zero |
| 88 | `IndexList` | server → client | that of the `ListIndexes` |
| 89 | `ReadServerLog` | client → server | client-chosen, non-zero |
| 90 | `ServerLog` | server → client | that of the `ReadServerLog` |
| 91 | `Validate` | client → server, from 1.1 | client-chosen, non-zero |
| 92 | `ValidationReport` | server → client, from 1.1 | that of the `Validate` |
| 93 | `ReadMetrics` | client → server, from 1.3 | client-chosen, non-zero |
| 94 | `Metrics` | server → client, from 1.3 | that of the `ReadMetrics` |
| 95 | `ManageSchemas` | client → server, from 1.4 | client-chosen, non-zero |
| 112 | `SchemaState` | server → client, from 1.4 | that of the `ManageSchemas` |
| 113 | `DescribeSchema` | client → server, from 1.5 | client-chosen, non-zero |
| 114 | `SchemaOutline` | server → client, from 1.5 | that of the `DescribeSchema` |
| 118 | `CreateRangeIndex` | client → server, from 1.10 | client-chosen, non-zero |
| 119 | `DropRangeIndex` | client → server, from 1.10 | client-chosen, non-zero |
| 120 | `SetCollectionSettings` | client → server, from 1.10 | client-chosen, non-zero |
| 125 | `TransferBackup` | client → server, from 1.19 | client-chosen, non-zero |
| 126 | `BackupTransfer` | server → client, from 1.19 | that of the `TransferBackup` |
| 127 | `Error` | server → client | that of the failed request, or 0 |
| 128 | `CheckIndexes` | client → server, from 1.21 | client-chosen, non-zero |
| 129 | `IndexesChecked` | server → client, from 1.21 | that of the `CheckIndexes` |

Ranges 22–31 (more query messages such as `Prepare` and `Cursor`), 32–47 (transactions) and 96–111 (change streams) are reserved for later packages.

A receiver MUST treat these as protocol errors: a length below 6, an unknown type, a set flag, a payload that does not decode as the message for its type, and a payload larger than the limit it announced.

### Frame size limits

Each side announces the largest payload it accepts (`Hello.max_frame_size`, `Welcome.max_frame_size`; 0 means 16 MiB). A sender MUST NOT exceed the peer's limit. Until `Welcome` has been received, both sides use 64 KiB. The client keeps to 64 KiB until it has received `Ready`: the limit the server announces in `Welcome` applies from login on, so a client that has not logged in cannot make the server buffer large frames. A receiver checks the limit as soon as it has read the length prefix, so it never buffers an oversized frame. On WebSocket, where the transport buffers a whole message first, the server reads at most a few hundred KiB before login, and treats more as a frame over the limit (`urdr:PROT0004`).

## 3. Connection lifecycle

```
client                                  server
  | Hello(versions, client info)  ----->  |
  | <-----  Welcome(version, features,    |
  |                 auth mechanisms)      |
  | AuthStart(mechanism, first msg) ---->  |
  | <-----  AuthChallenge(data)            |   SCRAM only
  | AuthResponse(data)  ------------->     |   SCRAM only
  | <-----  Ready(final data, user)        |
  |                                        |
  | Execute #1, Execute #2 ...  ------>    |   requests may overlap
  | <-----  ResultChunk #1 / #2 ...        |
  | <-----  ResultEnd #1 | Error #1        |
  | Goodbye  ----------------------->      |
```

1. The client MUST send `Hello` as its first frame. The server MUST answer with `Welcome`, or with a fatal `Error` (`urdr:PROT0001`) if no protocol version is shared.
2. The client then authenticates. Query messages before `Ready` are protocol errors.
3. After `Ready`, the client may have many requests in flight on one connection, up to a limit the server sets (64 by default). A request beyond it fails at once with `urdr:LIMT0003`, which is not fatal: the client can send it again when another has finished. The server also limits how many connections it keeps open, in all and from one address; it closes one more before its TLS handshake.
4. Either side may send `Goodbye` and then close. After sending or receiving `Goodbye`, a peer MUST NOT start new requests.

### Version negotiation

`Hello.versions` lists one entry per supported major version, with the highest supported minor for that major. The server picks the highest major both support. For that major it uses the lower of the two minors, and it reports the choice in `Welcome.version`. Within a major version, changes are additive only (see §7).

### Authentication

Authentication follows the SASL pattern: `AuthStart` carries the mechanism and its first message, and `AuthChallenge` / `AuthResponse` repeat as the mechanism requires. `Ready` carries the mechanism's final server data.

| Mechanism | Exchange |
| --- | --- |
| `SCRAM-SHA-256-PLUS` | RFC 5802 / RFC 7677 with `tls-exporter` channel binding (RFC 9266). Preferred over TLS. |
| `SCRAM-SHA-256` | Same without channel binding. For WebSocket clients that cannot reach TLS keying material. |
| `TOKEN` | From 1.9. `initial_response` is a login token (below) as UTF-8; the server answers `Ready` directly, with empty `final_data`. |

The client MUST verify the SCRAM server signature in `Ready.final_data` before sending queries. A failed attempt ends with a fatal `Error` (`urdr:AUTH0001`), the same code for an unknown user, a wrong password and a token that is not valid.

After 5 failed password logins from one address within 15 minutes, that address waits before its next one: 1 second, doubling with each further failure up to 60 seconds, until a login succeeds. The HTTP API on the same port counts the same failures. A SCRAM `AuthStart` from an address that must still wait ends with a fatal `Error` (`urdr:AUTH0004`) whose message says how long, and `Goodbye`. An IPv6 address counts by its `/64` network. `TOKEN` logins are neither counted nor held back, since a token cannot be guessed.

### Login tokens

From 1.9 (decision `login-tokens`), a logged-in client can ask for a **login token**: a random secret that logs its user in again with the `TOKEN` mechanism, without the password, for example after a browser page reloads. Servers that speak 1.9 list `TOKEN` in `Welcome.auth_mechanisms`, after the SCRAM mechanisms; a client MUST NOT use it before 1.9 is negotiated.

| Request | Answer on success |
| --- | --- |
| `CreateToken` | `Token` |
| `RevokeToken` | `ResourceDone` |

- **Whose token.** `CreateToken` makes a token for the connection's own user; any user may send it, whichever mechanism the connection logged in with, so a client can swap its token for a fresh one before it runs out. It is refused with `urdr:AUTH0003` if the user's credential changed, or the user was dropped, since the connection logged in.
- **How long.** `Token.expires_in_seconds` says how long the token is valid, one hour on this server. A token ends sooner when the server restarts, when the user's credential changes or the user is dropped, when `RevokeToken` names it, or when its user holds too many: a user has at most 20 tokens at once, and a new one ends their oldest. Ending a token does not close connections that already logged in with it.
- **The same tokens as the HTTP API.** A token from `CreateToken` is also an HTTP bearer token (`docs/http-api.md`), and a token from `POST /v1/tokens` logs in with `TOKEN`.
- **Ending one.** `RevokeToken` ends the token it names and answers `ResourceDone`, also when the token had already ended, so a client can always send it when its user logs out.
- **Keeping one.** A token is as good as the password until it ends. The server keeps only a hash of it. Clients SHOULD keep it no longer than they need it, for example for one browser tab, and send `RevokeToken` when the user logs out. The `TOKEN` login has no server signature, so the client relies on TLS to know it reached the right server.

## 4. Queries

`Execute` runs one query. Its frame's request id MUST be non-zero and MUST NOT match another request still in flight on the connection. The server answers with zero or more `ResultChunk` frames, then exactly one `ResultEnd` (success) or `Error` (failure), all with the same request id. Frames of different requests may interleave.

- **Time limit.** `timeout_ms` limits how long the query may evaluate; 0 asks for none. The server has a limit of its own (5 minutes unless its administrator chose otherwise), which a request can shorten but not lengthen. A query that runs out fails with `urdr:TIME0001`. The server also runs only so many queries at once; one beyond that waits for its turn, and the wait counts against its time limit. Queries that are steps of a transaction (§4e) do not wait.
- **Threads.** From 1.16, `cores` is the most threads the query may run the turns of its loops on; 0 asks for the server's number, which is the machine's cores, at most four, unless its administrator chose otherwise (decision `query-cores`). The server's number is the most a request gets: a request can ask for fewer threads, never for more, and a number above it is not an error. The result is the same bytes for every number. A server before 1.16 ignores the field and runs the query on one thread.

- **Language and version.** `language` defaults to XQuery and `language_version` to the server default. A version declaration in the query prolog wins over `language_version`, so a query keeps its meaning however it is sent (architecture invariant 11).
- **External variables.** Each variable is bound to a `Value`, a sequence of `ValueItem`s. Common atomic types have their own cases. Any other atomic type is sent as `TypedAtomic` (type name plus lexical form). `xml` is parsed into a document node under the same security limits as stored documents, and `json` is parsed as by `fn:parse-json`.
- **Context document.** `context_database` and `context_path` name a stored document (see §4a) that becomes the query's initial context item, so `//lemma` searches that document. Without them the context item is absent, and a query that needs it fails with `err:XPDY0002`. Searching many documents at once is done with `fn:collection` and `fn:doc` as they become available.
- **Explain.** With `explain` set, the server parses and plans the query but does not run it, so it reads and changes nothing. It answers with one `ResultChunk` holding a single `ResultItem` of kind `ATOMIC` and type `xs:string`, whose data is the query plan as indented UTF-8 text (one operator per line), and then `ResultEnd`. The plan's wording is for people and may change between server versions; clients MUST NOT parse it. A query that does not compile ends with `Error`, as it would without `explain`. Permission checks are the same as for running the query. `output` is ignored.
- **Output.** `output.method` selects Serialization 3.1 output (XML, JSON, adaptive, text, HTML, XHTML). `output.parameters` sets further serialization parameters. The query's own `declare option output:...` declarations apply by default; a method or parameter set here takes precedence over them. An unspecified method keeps the query's declared method, or XML when it declares none (decision `output-precedence`).

### Results

Each `ResultItem` is one item of the result sequence, serialized on its own with the requested method, with its kind (and, for atomic values, its type) alongside. Clients can therefore stream items one at a time, without parsing a wrapper document.

An item larger than the frame limit is split: every piece but the last has `continued = true`, and the next `ResultItem` for the same request carries the next piece. Pieces of one item are never interleaved with other items of the same request.

`ResultEnd` carries the item count and the server execution time, and from 1.2 the number of stored documents the query created, changed, renamed or deleted.

### Updates

From 1.2 the server lists `XQUF30` in `Welcome.languages`: XQuery queries may use the XQuery Update Facility 3.0, `fn:put`, and the updating functions `urdr:delete-document` and `urdr:rename-document`. An updating query works out its changes in one snapshot and saves them all in one transaction, or nothing. It fails with `urdr:TXN0001` if another transaction changed one of its documents first; nothing is changed then, and running it again is safe. Its changes must stay in one database (`urdr:TXN0002`), and it may not name one document in two of `fn:put`, `urdr:delete-document` and `urdr:rename-document` (`urdr:UPD0001`). It needs `write` on each collection it changes. A server that does not list `XQUF30` rejects update syntax with `err:XPST0003`. Update queries can also be steps of a transaction (§4e).

### Full Text

The server lists `XQFT30` in `Welcome.languages` when queries may use XQuery and XPath Full Text 3.0: `contains text` with its match options and positional filters, and score variables (`for $x score $s`, `let score $s`). Thesauri and stop-word lists named in a query are documents in the database, found by URI. This is a value of an existing field, so it needs no new protocol version; a server that does not list `XQFT30` rejects `contains text` with `err:XPST0003` or `urdr:NIMP0001`.

### Cancellation

`Cancel` carries the request id of the request to stop in its frame header. The server stops that request and ends it with `Error` `urdr:CANC0001`. If the request has already finished, the server ignores the `Cancel`. `Cancel` gets no reply of its own.

### Stylesheets

`Transform` (protocol 1.1, decision `transform-request`) runs an XSLT 3.0 stylesheet; 1.0 and 2.0 stylesheets run unchanged. Its request id follows the rules of `Execute`, and `Cancel` works on it.

- **Stylesheet.** `stylesheet_database` and `stylesheet_path` name a stored document (§4a). With `stylesheet_text`, that text is the stylesheet, read as if it were stored at that path. Its base URI is `urdr:/database/path`: `xsl:import`, `xsl:include` and relative `fn:doc` URIs resolve against it, and `/database/path` names a document of any database. A `stylesheet_text` sent with neither database nor path has the base URI `urdr:/`, as a stylesheet `fn:transform` runs from a query, so `/database/path` still names a stored document; it has no stored place, so its relative URIs name nothing. Other schemes are not read.
- **Source.** `source_database` and `source_path` name the stored source document, or `source_text` carries it, read as if stored at that path when one is given. It is the global context item and the initial match selection. Without a source the stylesheet needs an initial template.
- **Entry.** `initial_template` names the template to call and `initial_mode` the mode to apply templates in, each as `local` or `Q{uri}local`; not both. With neither, `xsl:initial-template` is called if the stylesheet has one, and templates are applied in the default mode otherwise.
- **Parameters.** `parameters` binds the stylesheet's top-level `xsl:param`s, with values as for external variables. A required parameter that is missing fails with `err:XTDE0050`.
- **Permissions and limits.** The server needs `read` on the stylesheet, its modules and the source document; a document named in `fn:doc` that the user may not read is not available (`FODC0002`). `timeout_ms`, `cores` (from 1.16) and the server's limits apply as for queries. A source the server streams is transformed on one thread whatever `cores` says.
- **Size.** The whole request travels in one frame, so sent texts must fit the server's frame limit.
- **Assertions.** From 1.12, `assertions` asks the server to check `xsl:assert` instructions. Without it they are not evaluated, as the XSLT specification asks. A failed assertion stops the run with its error code, `err:XTMM9001` unless the instruction names another. A server before 1.12 ignores the field.

From 1.12 the server first sends one `TransformMessage` frame for each message the stylesheet made: the output of each `xsl:message`, of each failed `xsl:assert`, and each warning a mode asks for with `warning-on-no-match` or `warning-on-multiple-match`, in the order they were made. A warning's `text` starts with `warning: `. Its `text` is the message's document serialized as XML without an XML declaration, so a message of plain text is that text; one larger than the frame limit is cut short. The messages come before the results, and also before `Error` when the transformation fails, so the message of an `xsl:message` with `terminate="yes"` arrives too. They count toward the result size limit, and those past it are left out. A connection that negotiated an earlier version gets no `TransformMessage` frames.

The server then answers with one or more `TransformOutput` frames, then `ResultEnd`, whose `item_count` is the number of results; or with `Error`. The principal result comes first, with an empty `href`, then the result of each `xsl:result-document`, in the order the stylesheet made them, with its `href` as written. Nothing is stored. Each result is serialized as its output definition says and carries its output method, media type and encoding. A result larger than the frame limit is split: every piece but the last has `continued = true`, the next `TransformOutput` carries the next piece, and only the first piece carries `href`, `method`, `media_type` and `encoding`. Errors carry XSLT's W3C codes (`err:XTSE0010`, `err:XTDE0050`), with the place in the stylesheet in the message.

A 1.0 server does not know these frame types and ends the connection over them (§7), so a client MUST NOT send `Transform` unless the negotiated version is 1.1 or later.

## 4a. Resources

Databases, collections and documents are managed with their own messages rather than through queries, so a read-only query never changes data and a large document streams in pieces instead of riding inside one query frame.

A database holds collections; collections hold documents. Inside a database, a collection is named by a path of `/`-separated segments (`dict`, `dict/haller`) and a document by its collection's path plus its name (`dict/haller/0001.xml`). A segment is non-empty, is not `.` or `..`, and contains no `/` and no control characters. The parent collection must exist before a collection or document is created in it.

Each resource request runs in its own transaction, committed before the server answers, unless from 1.2 it is a step of an open transaction (§4e). Its request id follows the same rules as `Execute` (§4), and it ends with exactly one `ResourceDone` (success) or `Error` frame. `Cancel` works on resource requests too.

| Request | Answer on success |
| --- | --- |
| `CreateDatabase`, `DropDatabase`, `CreateCollection`, `DropCollection`, `DeleteDocument`, `CreateFullTextIndex`, `DropFullTextIndex`, `CreateRangeIndex`, `DropRangeIndex`, `SetCollectionSettings`, `DeferValueIndex`, `BuildValueIndexes` | `ResourceDone` |
| `StoreDocument` | `ResourceDone`, after the last piece is stored |
| `RetrieveDocument` | one or more `DocumentData`, then `ResourceDone` |
| `CompactDatabase` | `DatabaseCompacted` |
| `CheckIndexes` (from 1.21) | `IndexesChecked` |
| `ListDatabases`, `ListCollection` | one or more `ResourceList`, then `ResourceDone` |
| `ListIndexes` | one or more `IndexList`, then `ResourceDone` |
| `Validate` | one or more `ValidationReport`, then `ResourceDone` |

- **Storing.** `StoreDocument.data` carries the document's bytes exactly as they are to be stored. `mode` chooses between create only, replace only, and create-or-replace (the default). If the document does not fit in one frame, `StoreDocument` carries the first piece with `continued = true`, and `DocumentData` frames with the same request id carry the rest, the last one with `continued = false`. The client MUST NOT send other frames for that request id in between.
- **Uploads in pieces.** The server holds the pieces of a `StoreDocument`, `Validate` or `DescribeSchema` in memory until the last one arrives, so it limits them. It refuses the first piece at once with `urdr:PERM0001` when the user may not write (for `Validate` and `DescribeSchema`, read) in the collection; with `urdr:LIMT0004` when the connection's unfinished uploads would hold more than the server allows (512 MiB by default), and the same for a later piece that would; and it drops an upload whose next piece does not arrive within its upload timeout (60 s by default) with `urdr:TIME0002`. Pieces of such an upload that are still on their way are ignored, so a client need not wait for them; it MUST NOT send further pieces once it has read the error. The server parses the whole document under the same security limits as any stored document (architecture invariant 16) and stores nothing if it is not well-formed.
- **Retrieving.** The server sends the document exactly as stored (architecture invariant 21), encoded in UTF-8: a document stored in another encoding comes back with `encoding="UTF-8"` in its XML declaration, so the declaration matches the bytes. It comes in `DocumentData` pieces no larger than the client's frame limit, the last with `continued = false`.
- **Binary resources** (protocol 1.6, decision `binary-store`). With `StoreDocument.kind = RESOURCE_KIND_BINARY` the server stores `data` as a binary resource: byte for byte, not parsed, in pieces as for a document. Unspecified or `RESOURCE_KIND_XML` stores an XML document as before. A document and a binary resource share one name space in a collection, so in `UPSERT` and `REPLACE` either replaces the other; `mode`, `expected_version` and `transaction` work as for a document, and `write` on the collection is needed. `RetrieveDocument` sends a binary resource exactly as stored, and `ResourceDone.kind` says whether it sent an XML document or a binary resource. Queries do not see binary resources. A server before 1.6 ignores `kind` and would parse the bytes as XML, so a client MUST NOT store a binary resource unless the negotiated version is 1.6 or later. On a connection that negotiated an earlier version, the server ignores `kind`, answers `RetrieveDocument` for a binary resource with `urdr:RES0001` as before, and leaves `ResourceDone.kind` unspecified.
- **Versions** (protocol 1.1, decision `conditional-store`). Every stored document and binary resource has a version, an opaque string that changes with every store and is never given to another document of the database, not even after a delete. Clients compare versions for equality only. `ResourceDone.version` carries the new version after `StoreDocument` and the version of the document sent after `RetrieveDocument`, read in the same snapshot; `ResourceEntry.version` carries it in listings; it is empty in other answers. With `StoreDocument.expected_version` or `DeleteDocument.expected_version` set, the server stores or deletes only if the document is still at that version: nobody stored, deleted or created it since. Otherwise it fails with `urdr:RES0004` and changes nothing, also when the document no longer exists. A store's `mode` is checked first, so `CREATE` still fails with `urdr:RES0002` and `REPLACE` with `urdr:RES0001`. The check and the write are one step: no other request comes between them. A 1.0 server ignores these fields, so a client MUST NOT send an expected version unless the negotiated version is 1.1 or later.
- **Full-text indexes.** `CreateFullTextIndex` declares a full-text index on a collection (work packages FT-02 and FT-03): its units (paths such as `//entry` or `//sense/example`, each matching node one search result), elements whose text joins the words around it (`inline`, added to the default TEI list or replacing it), elements left out (`skip`), the language of text without `xml:lang` (`cs`, `la`, `en` or none), whether Latin text uses the medieval spelling rules, and from 1.14 whether each word is also filed under its lemmas (`lemmas`), so that `ft:search` with option `lemma` uses the index (work package FT-07). A server before 1.14 ignores `lemmas` and builds the index without them, so a client MUST NOT set it unless the negotiated version is 1.14 or later. The server builds it for the stored documents in the same transaction and keeps it up to date; queries use it for `ft:search` over its unit paths. An element name is written `local` (no namespace), `Q{uri}local`, `*:local`, `Q{uri}*` or `*`. `DropFullTextIndex` removes one. Both need `manage` on the collection. An invalid definition fails with `urdr:INDX0001`, a taken name with `urdr:RES0002`.
- **Range indexes** (protocol 1.10, decision `index-admin`). `CreateRangeIndex` declares a range index on a collection: `target`, a path from the document node of child, attribute and `//` steps with name tests (`//entry`; names written as in XQuery: `entry`, `Q{uri}entry`, `*:entry`, `Q{uri}*`, `*`), and one or more key fields, most significant first. Each field is an XQuery expression evaluated with the target node as context item (`@date`, `form/orth`) and a type: string, integer, decimal, double, date, dateTime or boolean, with values cast to it; a value that does not cast is left out. A string field may name a collation URI, and is in codepoint order without one; another type with a collation, an unspecified type, no fields or an invalid target fail with `urdr:INDX0001`, and so does a key expression that fails on a stored document. The server builds the index for the stored documents in the same transaction and keeps it up to date; queries whose context is a document of the collection use it where its answer is exact. `DropRangeIndex` removes one (`urdr:RES0001` if there is none of that name). Both need `manage` on the collection; a taken name fails with `urdr:RES0002`.
- **Collection settings** (protocol 1.10, decision `index-admin`). `SetCollectionSettings` changes the settings it sets and keeps those it leaves unset; with none set it changes nothing, but still fails as a change would for a missing collection or a user without the right. It needs `manage` on the collection. `value_index` turns the collection's value index off or on. Off, lookups in the collection use the path index at once, and the index's entries for the collection are dropped at the next value index build. On, the index is deferred as by `DeferValueIndex` and built from the documents: at once when the user also has `manage` on the database and no other transaction is running, otherwise when the database has been idle for five minutes or next opens, or at `BuildValueIndexes`. `ListIndexes` shows it as deferred until then. The collection collation is not a setting here: no index reads it.
- **Bulk imports.** `DeferValueIndex` turns off the value index of a collection for an import (decision `bulk-import`): the documents stored next are stored without value entries, several times faster, and each is visible as soon as it is stored. Since 24 Nov 2026 it also turns off the collection's full-text and range indexes in the same way. Until the indexes are built, queries in the collection give the same answers but do not use them. `BuildValueIndexes` builds every deferred value index of the database from its documents in one step, then the deferred full-text and range indexes; writes to the whole database wait meanwhile. `DeferValueIndex` needs `write` on the collection named. `BuildValueIndexes` needs `manage` on the database, as `CompactDatabase` does, because the pause it causes does not depend on the collection named; a client that may only write leaves the build to the server. The server also builds deferred indexes when the database has been idle for five minutes and when it opens the database, so an import cut short leaves no index off for long. `DeferValueIndex` does nothing for a collection whose value index is off.
- **Listing.** `ListDatabases` lists the databases the user can see: those they may manage, or read at least one collection of. `ListCollection` lists what is directly in one collection, its sub-collections and its documents, not those of the collections inside it; with `path` empty it lists the database's top-level collections. It needs `read` on the collection, or for a database's top level `manage` on the database or `read` on any of its collections, and it lists only the collections the user may read. Without that access, it fails with `urdr:PERM0001` whether or not the database exists, so names are not revealed; otherwise a missing database or collection fails with `urdr:RES0001`. Names come in name order, collections as paths within the database, and each document or binary resource with its kind, size and creation and change times (decision `listing-requests`). A long listing may be split over several `ResourceList` frames, and the client concatenates each list in order. From 1.18, `ListCollection.transaction` names an open transaction on the database (§4e) and lists the collection as that transaction sees it: the collections and documents of its snapshot, with its own stores and deletions, and nothing committed by others after it began; with `path` empty, the database's top-level collections as they were then. Like any step it keeps the transaction from going idle. With the transaction's snapshot for every listing and `RetrieveDocument` in the same transaction, a client reads the whole database as it was at one moment, as `urdr export` does (decision `xml-export`). A transaction on another database fails with `urdr:TXN0002`, one that is not open with `urdr:TXN0003`. A server before 1.18 ignores the field and lists what is committed now, so a client MUST NOT count on one moment unless the negotiated version is 1.18 or later.
- **Listing indexes.** `ListIndexes` reports the indexes of one collection, or with `collection` empty those of every collection of the database the user may read, in path order (decision `list-indexes`). For each collection it gives whether the collection keeps a value index, whether `DeferValueIndex` turned that index off until it is built, its full-text indexes by name, each with the definition `CreateFullTextIndex` gave: `inline` holds what was added to the default list, or the whole list when `replace_inline` is true, and from 1.10 its range indexes by name, each with the definition `CreateRangeIndex` gave, the target written so that it declares the same index again (names in no namespace bare, others as `Q{uri}local`). It needs `read` on the collection; for a whole database, the same access as `ListCollection` with `path` empty, and a user without it gets `urdr:PERM0001` whether or not the database exists. Otherwise a missing database or collection fails with `urdr:RES0001`. A long answer may be split over several `IndexList` frames, and the client concatenates `collections` in order.
- **Validating.** `Validate` (protocol 1.1) checks a text against its schemas as the document `path` would be stored, and stores nothing (decision `validate-request`). Its text arrives like `StoreDocument`'s, with `continued` and `DocumentData` pieces. `schema` names the schema; when it is empty, the server takes those the text's `xml-model` processing instructions, `xsi:schemaLocation` or `xsi:noNamespaceSchemaLocation` attributes and, from 1.7, DOCTYPE name. Before 1.7 the server checks XML Schema only. From 1.7 each hint is checked in its own language: an `xml-model`'s `schematypens` says it (XML Schema, RELAX NG, ISO Schematron), else `type="application/xml-dtd"` or `"application/relax-ng-compact-syntax"`, else the file name's ending (`.xsd`, `.rng`, `.rnc`, `.sch`, `.dtd`); when the schema document's element is of another language than the hint says, the element wins. `phase` on an `xml-model` naming Schematron runs that phase. A DOCTYPE with a system identifier names a DTD, and so does one whose internal subset declares elements; one that only declares entities names nothing. A RELAX NG grammar's embedded Schematron rules run with it, unless a Schematron hint names the same grammar, which then runs them once. A `schema` the request names is read by its ending, or else by its document element. A DTD and a compact-syntax schema are stored as binary resources. Each issue gives its `language`, and its `severity`: `ERROR`, or `WARNING` and `INFO` for Schematron checks whose role is `warning`, `warn` or `nonfatal`, or `info` or `information`; those leave the status `VALID`. `languages` on the first frame lists the languages checked. When a hint's schema is not stored, the others are still checked and `note` says what was left out; only when nothing was checked is the status `NO_SCHEMA`. A Schematron rule that fails while it runs stops that schema's check, which `note` says, and does not fail the request. A location is resolved against `path`, and `/db/path` names a stored document of any database. `ValidationReport` gives `status`: `VALID`, `INVALID`, or `NO_SCHEMA` when nothing was checked, with `note` saying why (the text names no schema, or names one that is not stored). A schema on the web (`https:`, or from 1.8 plain `http:` the user agreed to) is downloaded once from a site the server's administrator lists and kept by the server; every later check uses that copy until an administrator refreshes it (decision `schema-sources`). From 1.8, `allow_http` says the user agreed to plain `http:` downloads, having been told that such a download can be read and changed on the way and that the server's copy is then used by everyone; a client sets it only then, and asks once per project. Without it, a plain `http:` schema on a listed site that the server has no copy of is not downloaded: that hint is left out as if not stored, `note` says why, and `http_schemas` on the first frame lists its address, so the client can ask and send the request again. A copy the server already has is used either way. `schemas` lists the paths of the schema documents read, and the addresses of those downloaded, includes and imports too. Each issue gives the constraint broken (such as `cvc-datatype-valid.1.2.1`; empty for a part of the schema the server cannot check yet; a Schematron check's `id`; empty for RELAX NG and DTD), the node's path with each step's position among same-named siblings (`/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[2]/@n`), in this form whatever the language, and a message. A long report may be split over several frames; `status`, `schemas`, `note` and `languages` are on the first, and the client concatenates `issues` in order. It needs `read` on `path`'s collection and on each schema, and a DTD's external entities are read the same way. A text that is not well-formed fails with `urdr:DOC0001`, a schema that does not load or cannot be downloaded with `urdr:SCHM0001`, a schema on a site the server does not list, not on `https:` (or plain `http:` with `allow_http`), or whose host is inside the server's own network with `urdr:PERM0001`.
- **Compacting.** `CompactDatabase` copies the newest version of every record of a database, packed, into fresh files that replace the old ones, so the files shrink to what the data needs (decision 77). It needs `manage` on the database. Reads and writes go on meanwhile; only the moment the files are replaced holds them up (decision `online-compaction`). It is refused with `urdr:STOR0001` while a transaction is open, and gives up when no moment without open transactions and long reads comes for ten minutes. `DatabaseCompacted` reports the records copied and the data file's size before and after. A failed compaction leaves the database as it was. `Cancel` does not stop a compaction once it has started.
- **Checking indexes** (protocol 1.21, decision `index-check`). `CheckIndexes` compares every index of a database with its documents: the server reads each document, works out the entries it should have in each index, and compares them with those stored. It changes nothing and needs `manage` on the database. It covers the database as it was when the check began; reads and writes go on meanwhile, and a compaction waits for it to end. `IndexesChecked` reports the documents and entries read and, in `problems`, each document whose entries in an index are not those it should have: the kind of index and its name if it has one, the collection and the document, how many entries were expected and stored, and in `detail` what else is known, in words whose wording may change between server versions. `kind` is `DOCUMENT` when the document itself cannot be read; `document` is empty when no document has the entries found. The server lists at most 1,000 problems, and fewer when more would not fit in a frame; `problem_count` counts them all, and the database is sound when it is 0. `waiting` names, with the same limits and `waiting_count` beside it, the collections whose indexes wait to be built: queries do not use those, and they were not checked. `Cancel` stops a check. A server before 1.21 does not know these frame types and ends the connection over them (§7), so a client MUST NOT send `CheckIndexes` unless the negotiated version is 1.21 or later.

## 4b. Users, roles and grants

Users log in (§3). A **role** is a named set of grants, and a user may do whatever any of their roles allows, plus whatever their own grants allow. A **grant** gives one privilege on one scope:

| Scope | `PermissionGrant` fields | Privileges |
| --- | --- | --- |
| the server | `database` and `collection` empty | `CREATE_DATABASE`, `MANAGE_USERS`, `FILES`, `NETWORK`, `PROCESSES` |
| a database | `database` set, `collection` empty | `READ`, `WRITE`, `MANAGE` |
| a collection and everything under it | both set | `READ`, `WRITE`, `MANAGE` |

**Sandbox.** A query works on the database only. `FILES`, `NETWORK` and `PROCESSES` let it read and write files, open connections and run programs, but only those the server's administrator has opened to queries in the server's configuration (folders, hosts and programs). Both are needed, and both are empty by default, so a query reaches nothing outside the database unless the administrator and a grant allow it. The server's own files are never reachable. A query that is refused fails with `urdr:PERM0001`.

`MANAGE` includes `WRITE`, which includes `READ`. A user who creates a database gets `MANAGE` on it as a grant of their own. Dropping a database or collection removes every grant on it. The built-in user `admin` and role `admin` allow everything and cannot be dropped or changed through these messages.

Every message below needs the `MANAGE_USERS` privilege, except `SetCredential` for the caller's own name and `ShowPrivileges`, which any user may send. Each one runs as a request like those in §4a and ends with exactly one `ResourceDone` or `Error`. A change is saved before `ResourceDone` and applies at once to every connection, including the next request of a user who is already logged in.

| Request | Answer on success |
| --- | --- |
| `CreateUser`, `DropUser`, `SetCredential`, `CreateRole`, `DropRole`, `AddRole`, `RemoveRole`, `Grant`, `Revoke` | `ResourceDone` |
| `ListUsers` | one or more `UserList`, then `ResourceDone` |
| `ListRoles` | one or more `RoleList`, then `ResourceDone` |
| `ShowPrivileges` | one or more `Privileges`, then `ResourceDone` |

- **Passwords never travel.** `CreateUser` and `SetCredential` carry a `ScramCredential`: the salt, iteration count, `StoredKey` and `ServerKey` that the client derives from the new password, exactly as RFC 5802 defines them, from the password prepared as at login (in 1.x, its UTF-8 bytes, without SASLprep). The server stores these and never sees the password (decision 50). The server refuses, with `urdr:RES0003`, fewer than 4096 iterations, a salt of fewer than 16 or more than 1024 bytes, or keys that are not 32 bytes. Clients SHOULD use a fresh random salt of at least 16 bytes and SHOULD refuse passwords shorter than 8 characters. The server cannot check password length itself.
- **Grants** go to a role or, with `holder` set to `user`, to a user directly. Granting what the holder already has, or revoking what it does not have, is not an error.
- **Names** of users and roles are 1–64 bytes of letters, digits, `_`, `-`, `.` and `@`. Any other name is refused with `urdr:RES0003`, as is an attempt to change the built-in `admin` user or role.
- **Own privileges.** `ShowPrivileges` answers with the caller's name, roles and every grant that applies to them, their own and their roles', each once, so that a client can offer only what the user may do (decision `own-privileges`). The built-in `admin` role allows everything and lists no grants; a client treats a user with it as allowed everything. The answer reports; the server still checks every request.
- **Lists** come in name order. Only the user list includes the built-in `admin`, which comes first. A long list may be split over several frames, and the client concatenates them.

## 4c. Backups

A **backup** is a packed copy of one database's newest committed data, taken at one moment, like the copy compaction makes (§4a). The server keeps it in its own backups folder (decision `database-backup`), where it stays when the database is dropped, until it is deleted. Each request below runs like those in §4a and ends with exactly one `Error` or the answer below.

| Request | Needs | Answer on success |
| --- | --- | --- |
| `BackupDatabase` | `MANAGE` on the database | `DatabaseBackedUp` |
| `ListBackups` | nothing; see below | one or more `BackupList`, then `ResourceDone` |
| `RestoreDatabase` | the `admin` role | `ResourceDone` |
| `DeleteBackup` | the `admin` role | `ResourceDone` |
| `TransferBackup` (from 1.19) | the `admin` role | one `BackupTransfer`, then `ResourceDone` |

- **Backing up.** The backup holds what was committed when it began. Reads and writes go on while the copy is made. `DatabaseBackedUp` is sent once the backup is durable and carries its `BackupInfo`. A failed backup leaves nothing behind and the database as it was. `Cancel` does not stop a backup once it has started.
- **Ids.** The server names each backup with an `id` that is unique among the backups of that database and sorts in the order they were made. Clients treat it as opaque. A backup is addressed by the database name and its id.
- **Listing.** An administrator (the `admin` role) sees every backup; any other user sees the backups of the databases they may currently manage. With `ListBackups.database` set, only that database's backups are listed. The list is ordered by database name, then id; a long list may be split over several frames, and the client concatenates them.
- **Restoring** creates the database `RestoreDatabase.name` from the backup, as it was when the copy was taken. The name must not exist (`urdr:RES0002`): a restore never replaces a database, so to put a backup in place of a database, drop the database first. Grants are not part of a backup: the caller gets `MANAGE` on the restored database, as on any database they create, and nobody else gets anything. Only administrators may restore or delete backups, because a backup can hold data whose grants were since removed, and `MANAGE_USERS` alone must not reach data its holder was never granted.
- **Errors.** An unknown database or backup id fails with `urdr:RES0001`, a malformed name with `urdr:RES0003`.
- **Copying a backup** (from 1.19, decision `backup-transfer`). `TransferBackup` copies a backup's files to the client, or a client's copy back to a server, so that a backup can be kept off the server's machine. A backup is the file `backup.json` and the files under `database/`; a file's `path` names it inside the backup with `/` between the parts. Each `action` is one request, so a client may keep several in flight:
  - `LIST_FILES` answers with `files`: every file of backup `id` of `database`, with its `size`.
  - `READ` answers with `data`: at most `length` bytes of file `path` from `offset`. It holds fewer at the end of the file, and fewer when more would not fit in a frame of the size the client accepts; a client asks again for the rest. At or past the end of the file it holds none.
  - `START_UPLOAD` answers with `upload`, a token naming a new upload for `database`, which need not exist. The upload is no backup yet: `ListBackups` does not list it, and a server MAY remove an unfinished one when it restarts (Urdr does).
  - `WRITE` writes `data` into file `path` of upload `upload`, from `offset`, creating the file and its folders as needed. Pieces may come in any order.
  - `FINISH_UPLOAD` checks that the upload holds exactly `files`, with those sizes, and that it is a backup: a `backup.json` saying when it was taken, and `database/`. It then becomes a backup of `database` and the answer's `backup` is its `BackupInfo`: its `id` comes from the time it was taken, and it counts as made by hand, so a server's schedule never deletes it. If the check fails, nothing becomes a backup and the upload stays, to be written again or cancelled.
  - `CANCEL_UPLOAD` drops upload `upload` and what was written into it.

  Every action needs the `admin` role (`urdr:PERM0001`), as restoring does: a backup holds a whole database, whatever its grants. A `path` that is not `backup.json` or under `database/`, or that has an empty, `.` or `..` part, or a `\`, `:` or other character some file system cannot hold, fails with `urdr:RES0003`, as do a malformed `upload` token, a missing action and an upload that fails the check. An unknown backup, file or upload fails with `urdr:RES0001`; a server without a backups folder fails with `urdr:NIMP0001`.

## 4d. Server log

The server keeps an entry for every login attempt and every request of a Ratatoskr session, over TCP or WebSocket, and from 1.13 for every HTTP API request (decision `http-scope`), in memory (decision `server-log`). It keeps the newest entries, at least 1,000 of them (Urdr keeps 10,000), and forgets them when it stops. An entry is written when its request ends, or for a login when the login succeeds or fails, and gets the next `id`, counted from 1 when the server starts.

| Request | Needs | Answer on success |
| --- | --- | --- |
| `ReadServerLog` | the `admin` role | one or more `ServerLog`, then `ResourceDone` |

- **Reading.** `ReadServerLog` asks for the entries whose `id` is greater than `after`: at most `limit` of them, the newest, in `id` order. `after` 0 and `limit` 0 ask for every entry the server keeps. Every `ServerLog` frame carries `last_id`, the `id` of the newest entry the server has. A client polls by asking again with `after` set to the last `id` it has; when `last_id` comes back lower than that, the server has restarted, and the client asks again with `after` 0. A long answer may be split over several frames, and the client concatenates `entries` in order.
- **What an entry holds.** When the request arrived; the session id from `Ready` (empty for a failed login); the user (for a login, the name the client gave); the client's IP address; the request's frame type (`AUTH_START` for a login); the database and path it named, or those of an `Execute`'s context document; in `detail`, what else it named, in words for people (a user, a role, a privilege granted, a full-text index, a backup id, a login's mechanism), whose wording may change between server versions; the first 4096 bytes of an `Execute`'s query and its `explain` flag; how it ended (`OK`, `ERROR` with the error, `CANCELLED`, or `DISCONNECTED` when the connection closed first); how long it took; and the items an `Execute` returned. An entry never holds a document's bytes, a credential or an external variable's value.
- **Not logged.** A `ReadServerLog` that succeeds is not logged, so a client that polls does not fill the log; a refused one is. A login is logged once it succeeds or fails; a client that leaves before that, or never sends `AuthStart`, is not. The HTTP API's health check is not logged.
- **HTTP API requests** (from 1.13). Each HTTP API request gets one entry when it is answered, also when its login fails. `transport` is `http`, `http_method`, `http_path` and `http_status` say what was asked and answered, and `session` is empty. `request` is the request that does the same: `EXECUTE` for `POST /v1/query`, `STORE_DOCUMENT`, `RETRIEVE_DOCUMENT` and `DELETE_DOCUMENT` for a document, `LIST_DATABASES`, `CREATE_DATABASE`, `DROP_DATABASE`, `LIST_COLLECTION`, `CREATE_COLLECTION` and `DROP_COLLECTION`, `TRANSFORM`, `VALIDATE`, `BEGIN`, `COMMIT` and `ROLLBACK` for transactions, `CREATE_TOKEN` and `REVOKE_TOKEN` for tokens, and `UNSPECIFIED` for a path that is no route. The database, path, query and error are filled in as for that request. A client that does not know `transport` shows the entry as that request. Entries of Ratatoskr requests leave the four fields empty or say `ratatoskr`.
- **Who may read it.** Only administrators: the built-in `admin` user and users with the `admin` role. The log shows every user's queries, so `MANAGE_USERS` alone is not enough. Anyone else gets `urdr:PERM0001`.
- **A file.** A server MAY also write the entries to a file its administrator names. Urdr appends one JSON object per line, in the proto3 JSON mapping of `ServerLogEntry`. The file is not part of the protocol.

### Metrics

From 1.3 an administrator can also read what the server has counted since it started (decision `server-metrics`). `ReadMetrics` is answered with one `Metrics` frame, then `ResourceDone`; anyone but the built-in `admin` user and users with the `admin` role gets `urdr:PERM0001`.

| Request | Needs | Answer on success |
| --- | --- | --- |
| `ReadMetrics` | the `admin` role | `Metrics`, then `ResourceDone` |

`Metrics` gives the server's version and uptime; for each transport (`ratatoskr`, and `http` for HTTP/1.1 and WebSocket) the connections open now and accepted since the start; for each kind of Ratatoskr request the server log counts, logins included as `AUTH_START` (HTTP API requests are not among them), how many ended with each outcome, their durations added up, and how many fell in each duration bucket; HTTP API requests by status code with the same duration figures; and each database's size on disk, named by its folder in the data directory. Buckets are not cumulative: entry *i* counts durations above bound *i*−1 and at most bound *i* of `bucket_bounds_seconds`, and one more entry counts those above every bound. From 1.20 it also gives the server's health as it is now: for each database, the bytes of its write-ahead log (`log_bytes`, part of `bytes`) and whether it takes changes (`writable`, false after its disk was full or failed, or if it cannot be opened); the free space and size of the disks that hold the `databases` and the `backups` (`disks`); and the memory the server uses (`memory_bytes`). A value the server cannot tell is unset, as all of them are from a server before 1.20, so a client MUST NOT read an unset one as zero or false. Like `ReadServerLog`, a `ReadMetrics` that succeeds is not logged, so a client may poll. A client MUST NOT send `ReadMetrics` unless the negotiated version is 1.3 or later.

### Schemas from the web

From 1.4 a client can see and change where the server downloads schemas from (decision `schema-sources`). A `Validate` whose schema is an `https:` address on a listed site has the server download it once and keep the copy; every later check, by any user, uses that copy until an administrator refreshes it. The list holds the sites of the server's configuration, which only it can change, and those administrators add with `ManageSchemas`, which the server keeps and applies at once. Downloads never reach addresses inside the server's own network (loopback, private, link-local and other special ranges), whatever the list says, and every redirect is checked again.

| Request | Needs | Answer on success |
| --- | --- | --- |
| `ManageSchemas` with `LIST` | a login | `SchemaState`, then `ResourceDone` |
| `ManageSchemas` with `ADD_SITE`, `REMOVE_SITE`, `REFRESH` or `FORGET` | the `admin` role | `SchemaState`, then `ResourceDone` |

`SchemaState` gives the state after the action: `fixed_sites`, `added_sites` and the `copies`, each with the address documents name it by, where it came from after redirects, its size, when it was downloaded and, from 1.8, `plain_http` for a copy downloaded over plain `http:`. `ADD_SITE` takes a host pattern in `site`, such as `tei-c.org` or `*.example.org` (subdomains only), optionally with `:PORT`; adding one already listed changes nothing, and a malformed one fails with `urdr:RES0003`. `REMOVE_SITE` removes one an administrator added; one of the configuration fails with `urdr:PERM0001`, one not listed with `urdr:RES0001`. Copies from a removed site stay but are not used. `REFRESH` downloads the copies at `urls` again, or all of them when `urls` is empty; a download that fails keeps the old copy and fails the request with `urdr:SCHM0001`. `FORGET` removes the copies at `urls`. A client MUST NOT send `ManageSchemas` unless the negotiated version is 1.4 or later.

### The sandbox

From 1.15 a client can see and change what queries may reach outside the database (P1-21). A query reads files only in folders the server opens, writes only in folders it opens for writing, and fetches only from hosts it opens, and only for users with the `files` or `network` grant. The server's configuration opens some, which only it can change; administrators open more with `ManageSandbox`: hosts freely, folders only under the configuration's folder roots. The server keeps those and applies them at once.

| Request | Needs | Answer on success |
| --- | --- | --- |
| `ManageSandbox` with `LIST` | a login | `SandboxState`, then `ResourceDone` |
| `ManageSandbox` with `ADD_FOLDER`, `REMOVE_FOLDER`, `ADD_HOST` or `REMOVE_HOST` | the `admin` role | `SandboxState`, then `ResourceDone` |

`SandboxState` gives the state after the action: `folder_roots`, `fixed_folders` and `added_folders` (each with its `path` and whether it is `writable`), `fixed_hosts` and `added_hosts`. An administrator sees everything; a user with the `files` grant sees the folders but not the roots, one with `network` the hosts, and anyone else gets empty lists. `ADD_FOLDER` takes `folder`, an existing folder under a folder root, and `writable`; adding one already added sets `writable`. A folder that does not exist or lies under no root fails with `urdr:RES0003`. `ADD_HOST` takes `host`, a pattern as the configuration's (`example.org`, `*.example.org`, optionally `:PORT`, or `http://name[:PORT]` for plain `http:`); adding one already listed changes nothing, a malformed one fails with `urdr:RES0003`. `REMOVE_FOLDER` and `REMOVE_HOST` remove one an administrator added; one of the configuration fails with `urdr:PERM0001`, one not listed with `urdr:RES0001`. A client MUST NOT send `ManageSandbox` unless the negotiated version is 1.15 or later.

### The limit administrators set

From 1.17 an administrator can read and set, while the server runs, the most threads one query or transformation may use (decision `kept-limits`). A number the server's configuration names holds, and only the configuration can change it. Where it names none, the number set with `ManageLimits` holds; the server keeps it and applies it to every request that starts afterwards. Where there is none either, the default holds: the machine's cores, at most four. A request can ask for fewer threads with `cores`, never for more. No other limit is set this way.

| Request | Needs | Answer on success |
| --- | --- | --- |
| `ManageLimits` with `LIST`, `SET_QUERY_CORES` or `FORGET_QUERY_CORES` | the `admin` role | `LimitsState`, then `ResourceDone` |

`LimitsState` gives the state after the action: `query_cores`, the threads a request that starts now may use; `configured_query_cores`, the configuration's number, 0 for none; `kept_query_cores`, the administrator's number, 0 for none; `default_query_cores`; and `most_query_cores`, the largest number that can be set. `SET_QUERY_CORES` takes `query_cores`, from 1 to `most_query_cores`; 0 or more fails with `urdr:RES0003`, and so does a request without an action. While the configuration names a number, `SET_QUERY_CORES` fails with `urdr:PERM0001`; `FORGET_QUERY_CORES` still forgets the administrator's. Anyone who is not an administrator gets `urdr:PERM0001` for every action. A client MUST NOT send `ManageLimits` unless the negotiated version is 1.17 or later.

### Schema outlines

From 1.5 a client can ask what a document's schema allows, for an editor to suggest it (decision `describe-schema`). `DescribeSchema` carries a text as `Validate` does, with the document's `path` and optionally a `schema`, in `data` and `continued` with further pieces in `DocumentData`; nothing is stored. The schema is found as for `Validate`: the one `schema` names, or else the one the text's location hints name (`xsi:schemaLocation` and `xsi:noNamespaceSchemaLocation` first, then an `xml-model` processing instruction naming RELAX NG), stored in the server or a copy from a listed site. XML Schema and RELAX NG in XML syntax are read. From 1.8 `allow_http` and `http_schemas` work as for `Validate`.

| Request | Needs | Answer on success |
| --- | --- | --- |
| `DescribeSchema` | `read` on the collection of `path` and on every schema document read | one or more `SchemaOutline`, then `ResourceDone` |

`SchemaOutline` lists, for each element name the schema declares, whether it may be the document element, the children it may have, whether it may hold text, the values its text may take when the schema lists them, and its attributes, each with whether it is required and the values the schema lists. `any_children` and `any_attributes` say that a wildcard allows more than the outline names. Where a schema gives elements of one name different content in different places, they are merged. A long outline is split over several frames, each within the client's frame size; `found`, `schemas` and `note` are on the first. If an element's own entry would not fit in half a frame, its children are cut short and `any_children` set. When no schema is named, or the one named is not stored, the answer has `found` false and `note` says why; a text that is not well-formed fails with `urdr:DOC0001`, a schema that cannot be read with `urdr:SCHM0001`. Nothing is kept between requests, so a changed schema shows in the next answer. A client MUST NOT send `DescribeSchema` unless the negotiated version is 1.5 or later.

## 4e. Transactions

From 1.2, a client can group several steps on one database into a transaction that is saved all together or not at all, and that sees its own changes before they are saved. `Begin` opens one on a database and is answered with `TransactionBegun`, whose `transaction` id the steps then carry. `Execute`, `StoreDocument`, `RetrieveDocument`, `DeleteDocument` and, from 1.18, `ListCollection` are steps when their `transaction` field is set; with it 0 they run in their own transaction as before. `Commit` saves the changes and `Rollback` throws them away; each is answered with `ResourceDone`, `Commit` once the changes are durable.

```
client                                  server
  | Begin(dict) #1  ------------------>   |
  | <-----  TransactionBegun(7) #1        |
  | StoreDocument(dict, a.xml, txn 7) #2  |
  | Execute(update query, txn 7) #3  -->  |
  | <-----  ResourceDone #2               |
  | <-----  ResultEnd(1 changed) #3       |
  | Commit(7) #4  ------------------->    |
  | <-----  ResourceDone #4               |
```

- **Connection** (decision U-D8). A transaction belongs to the connection that began it. Its id is unique among that connection's open transactions and names nothing on any other connection. When the connection closes, for any reason, the server rolls back every transaction still open on it.
- **Order.** Steps of one transaction run one at a time, in the order the server received them, and `Commit` and `Rollback` run after the steps received before them. A `StoreDocument` sent in pieces counts as received when its last piece arrives. A client may send the next step before the last one is answered.
- **Isolation.** A transaction reads its database as it was at `Begin`, plus its own changes. It does not see what others commit meanwhile. When two transactions change the same document, the one that writes it second fails with `urdr:TXN0001` at that write, whether or not the first has committed yet.
- **One database.** A `StoreDocument`, `RetrieveDocument`, `DeleteDocument` or `ListCollection` step that names another database than `Begin` did, or an update query that would change another database, fails with `urdr:TXN0002` and leaves the transaction as it was. A query step may read other databases; it reads them as they are when it runs.
- **Failed steps** (decision U-D7 in `docs/work-packages/update.md`). A step that fails before it changed anything (a static error, a missing document, a permission error) leaves the transaction open, and the client may carry on. A step that fails while changing data (a write conflict, an index key that fails, a storage error) rolls the whole transaction back. Steps, and `Commit`, sent to a transaction that is no longer open fail with `urdr:TXN0003`. `Rollback` answers `ResourceDone` even then, so a client can always end with `Rollback`. A cancelled step counts as failed.
- **Idle timeout.** The server rolls back a transaction that has had no step for longer than its idle timeout (5 minutes by default), so that a forgotten transaction does not hold back other work. Later steps fail with `urdr:TXN0003`.
- **Permissions.** `Begin` fails with `urdr:RES0001` if the database does not exist. Each step needs the permissions it needs on its own, checked when it runs.
- **Commit.** A failed `Commit` saves nothing, and the transaction is over either way.

A 1.1 server does not know these frame types and ends the connection over them (§7), so a client MUST NOT send them, or set `transaction` on a step, unless the negotiated version is 1.2 or later. A 1.1 server would ignore the `transaction` field and run the step on its own.

## 5. Errors

`Error` carries the error code as a namespace URI, a conventional prefix and a local name, plus a message, an optional source span and a `fatal` flag.

- Query errors use the W3C codes in `http://www.w3.org/2005/xqt-errors` (prefix `err`), for example `err:XPST0003`, with the span of the offending source (architecture invariant 13).
- Errors of the EXPath File functions use their own codes in `http://expath.org/ns/file` (prefix `file`), for example `file:not-found`, with the span of the call.
- Urdr's own errors use `urn:urdr:errors` (prefix `urdr`):

| Code | Meaning | Fatal |
| --- | --- | --- |
| `urdr:PROT0001` | No common protocol version | yes |
| `urdr:PROT0002` | Malformed frame or payload | yes |
| `urdr:PROT0003` | Unknown frame type, reserved flag set, or message not allowed in this state | yes |
| `urdr:PROT0004` | Frame exceeds the announced size limit | yes |
| `urdr:PROT0005` | Request id 0 or already in use | no |
| `urdr:AUTH0001` | Authentication failed | yes |
| `urdr:AUTH0002` | Mechanism not offered | yes |
| `urdr:AUTH0003` | `CreateToken` after the user's credential changed or the user was dropped | no |
| `urdr:AUTH0004` | Too many failed logins from this address; the message says how long to wait | yes |
| `urdr:CANC0001` | Request cancelled by the client | no |
| `urdr:TIME0001` | Request exceeded its time limit, its own or the server's, including any wait for its turn | no |
| `urdr:TIME0002` | An upload sent in pieces was dropped: its next piece did not arrive in time | no |
| `urdr:LIMT0001` | Query exceeded the server's memory limit for one query; every XML tree it parses counts at its own size | no |
| `urdr:LIMT0002` | Query results exceeded the server's result-size limit; results already sent stand | no |
| `urdr:LIMT0003` | Too many requests in flight on this connection; nothing was done | no |
| `urdr:LIMT0004` | The connection's unfinished uploads would hold more than the server allows; the upload was dropped | no |
| `urdr:LIMT0005` | The queries running on the server hold all the memory it lets queries hold together (decision `query-memory-budget`). Nothing was changed; the request may succeed when sent again later, unlike `urdr:LIMT0001`, which the request itself caused | no |
| `urdr:RES0001` | Database, collection, document, user, role, backup, full-text or range index not found | no |
| `urdr:RES0002` | Database, collection, document, user, role, full-text or range index already exists | no |
| `urdr:RES0003` | Invalid name or credential, or an attempt to change the built-in administrator | no |
| `urdr:RES0004` | The document is not at the expected version: it was stored, deleted or created since that version was read; nothing was changed | no |
| `urdr:DOC0001` | Document is not well-formed XML or breaks a parser limit | no |
| `urdr:SCHM0001` | A schema named for validation does not load: not well-formed, or not a valid schema | no |
| `urdr:PERM0001` | The user lacks the permission for this operation | no |
| `urdr:INDX0001` | An index definition is invalid, or a store was refused because an index key expression failed on it | no |
| `urdr:FTQY0001` | A full-text query given to `ft:search` or `ft:snippet` is invalid | no |
| `urdr:NIMP0001` | The query or request uses a feature not implemented in this server build | no |
| `urdr:TXN0001` | Write conflict: another transaction changed the same document first. Nothing was changed by the failed request; a transaction it was a step of is rolled back. Safe to retry | no |
| `urdr:TXN0002` | A step or update query names more than one database | no |
| `urdr:TXN0003` | The transaction is not open: it was committed or rolled back, or its idle timeout rolled it back, or it was begun on another connection | no |
| `urdr:UPD0001` | An update query names one document in two of `fn:put`, `urdr:delete-document` and `urdr:rename-document` | no |
| `urdr:STOR0001` | The server's storage failed (a disk error or damaged database files); the request had no effect | no |

After a fatal error, the server sends `Goodbye` (reason `PROTOCOL_ERROR`, or `NORMAL` after an authentication failure) and closes the connection.

## 6. Encoding rules

Payloads use the Protocol Buffers binary encoding of the messages in `proto/`. To make the shared test vectors byte-exact across implementations:

- encoders write fields in field-number order and omit fields that have their default value (proto3 implicit presence); a oneof member is written even when it holds its default value;
- the schema declares fields in field-number order, puts a oneof last in its message, and uses no `map<>` fields;
- decoders MUST skip unknown fields, which is what lets newer peers add fields within a major version.

`test-vectors/v1.json` gives each vector's message in the proto3 JSON mapping alongside the exact frame bytes. A conforming codec MUST encode each message to exactly those bytes and decode those bytes back to an equal message. The Rust crate `urdr-protocol` and the TypeScript client `@urdr/client` both run every vector in CI.

## 7. Versioning

Within major version 1, the following are allowed in a minor version: new fields, new messages, new frame types and new enum values. A new frame type or message is only sent once the negotiated minor version includes it. Field numbers and enum values are never renumbered, retyped or reused; removed ones are marked `reserved`. Anything else needs a new major version, which gets its own `proto/urdr/ratatoskr/v2` package.

| Version | Adds |
| --- | --- |
| 1.0 | Everything not listed below |
| 1.1 | Document versions: `StoreDocument.expected_version`, `DeleteDocument.expected_version`, `ResourceDone.version`, `ResourceEntry.version` and the error `urdr:RES0004` (decision `conditional-store`); `Validate` and `ValidationReport` (frame types 91 and 92) and the error `urdr:SCHM0001` (decision `validate-request`). Stylesheets: `Transform` and `TransformOutput` (frame types 20 and 21, §4, decision `transform-request`) |
| 1.2 | Transactions (§4e, work package U-06): `Begin`, `TransactionBegun`, `Commit` and `Rollback` (frame types 32 to 35), the `transaction` field of `Execute`, `StoreDocument`, `RetrieveDocument` and `DeleteDocument`, and the errors `urdr:TXN0001`, `urdr:TXN0002` and `urdr:TXN0003`. Updates (§4): `XQUF30` in `Welcome.languages`, `ResultEnd.documents_changed` and the error `urdr:UPD0001` |
| 1.3 | Metrics (§4d, decision `server-metrics`): `ReadMetrics` and `Metrics` (frame types 93 and 94) |
| 1.4 | Schemas from the web (§4d, decision `schema-sources`): `ManageSchemas` and `SchemaState` (frame types 95 and 112) |
| 1.5 | Schema outlines (§4d, decision `describe-schema`): `DescribeSchema` and `SchemaOutline` (frame types 113 and 114) |
| 1.6 | Binary resources (§4, decision `binary-store`): `StoreDocument.kind` and `ResourceDone.kind`; `RetrieveDocument` sends binary resources |
| 1.7 | Validation in every schema language (§4, decision `validate-request`): `Validate` checks RELAX NG, Schematron and DTD hints too; `ValidationIssue.language`, `ValidationIssue.severity`, `ValidationReport.languages` and the enums `SchemaLanguage` and `ValidationSeverity` |
| 1.8 | Schemas on plain `http:` after the user agrees (§4, decision `schema-sources`): `Validate.allow_http`, `DescribeSchema.allow_http`, `ValidationReport.http_schemas`, `SchemaOutline.http_schemas` and `SchemaCopy.plain_http` |
| 1.9 | Login tokens (§3, decision `login-tokens`): `CreateToken`, `Token` and `RevokeToken` (frame types 115 to 117), the `TOKEN` login and the error `urdr:AUTH0003` |
| 1.10 | Index administration (§4, decision `index-admin`): `CreateRangeIndex`, `DropRangeIndex` and `SetCollectionSettings` (frame types 118 to 120), the enum `RangeKeyType`, and `CollectionIndexes.range` in `IndexList` |
| 1.11 | Not used: two changes claimed it at once, and the second became 1.13 |
| 1.12 | Stylesheet messages and assertions (§4, decision `transform-request`): `TransformMessage` (frame type 22) and `Transform.assertions` |
| 1.13 | HTTP API requests in the server log (§4d, decision `http-scope`): `ServerLogEntry.transport`, `http_method`, `http_path` and `http_status` |
| 1.14 | Full-text indexes with lemmas (§4, work package FT-07): `CreateFullTextIndex.lemmas` and `FullTextIndexInfo.lemmas` |
| 1.15 | The sandbox (§4d, P1-21): `ManageSandbox` and `SandboxState` (frame types 121 and 122) |
| 1.16 | The threads of one request (§4, decision `query-cores`): `Execute.cores` and `Transform.cores` |
| 1.17 | The limit administrators set (§4d, decision `kept-limits`): `ManageLimits` and `LimitsState` (frame types 123 and 124) |
| 1.18 | Listing in a transaction (§4, decision `xml-export`): `ListCollection.transaction` |
| 1.19 | Copying backups (§4c, decision `backup-transfer`): `TransferBackup` and `BackupTransfer` (frame types 125 and 126), `BackupFile` and the enum `BackupTransferAction` |
| 1.20 | The server's health in the metrics (§4d, decision `server-metrics`): `Metrics.disks` with `DiskSpace`, `Metrics.memory_bytes`, `DatabaseSize.log_bytes` and `DatabaseSize.writable` |
| 1.21 | Checking indexes (§4a, decision `index-check`): `CheckIndexes` and `IndexesChecked` (frame types 128 and 129), `IndexProblem` and the enum `CheckedIndex` |
