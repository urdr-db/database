# @urdr/client

TypeScript client for Urdr, the only official driver (decision 13). Pre-alpha. Licensed under Apache-2.0.

For a step-by-step guide to building an application with it (connecting, queries, results, XSLT, documents, errors and a complete example), see [Building an app in TypeScript](https://github.com/silencesys/dh--urdr/blob/main/docs/guide/typescript/connecting.md) in the user guide.

```sh
npm install @urdr/client
```

```ts
import { readFileSync } from "node:fs";
import { connect } from "@urdr/client";

const db = await connect({
  host: "localhost",
  port: 7878,
  username: "admin",
  password: process.env.URDR_PASSWORD!,
  // Only for a server with a self-signed certificate (`urdr init --self-signed`):
  ca: readFileSync("urdr-data/tls/server.crt", "utf8"),
});

await db.createDatabase("dict");
await db.createCollection("dict", "haller");
await db.storeDocument("dict", "haller/1.xml", readFileSync("haller.xml"));

// The context document is where `//` starts searching.
const context = { database: "dict", path: "haller/1.xml" };
console.log(await db.queryJson("//lemma[. = 'všemír']/ancestor::entry/@num", { context })); // ["1"]

// User input goes in as a variable, never into the query text.
const search = "declare variable $word as xs:string external; //lemma[. = $word]/ancestor::entry/@num";
console.log(await db.queryJson(search, { context, variables: { word: "všemír" } })); // ["1"]

for await (const item of db.stream("//lemma", { context })) console.log(item.text());

const bytes = await db.retrieveDocument("dict", "haller/1.xml"); // the stored document (architecture invariant 21)
db.close();
```

## What it does

- Connects over TLS 1.3 (`node:tls`, ALPN `ratatoskr/1`) and logs in with SCRAM-SHA-256-PLUS: the password never leaves the client, and channel binding ties the login to this TLS session so a man in the middle cannot relay it. The client also checks the server's SCRAM signature before it sends anything else.
- Runs queries with `query` (all items), `queryJson` (items parsed as JSON) or `stream` (items as they arrive; when done, the generator returns the run's summary, with `documentsChanged` for update queries). Each item carries its kind and, for atomic values, its type. Options: language, output method and serialization parameters, external variables (strings, numbers, `bigint`, booleans, `{ type: "xs:date", lexical: "2026-11-19" }`, `{ xml }`, `{ json }`, or an array of these for a sequence; a whole `number` is sent as `xs:integer`, any other as `xs:double`), time limit, context document, and an `AbortSignal` that cancels the query on the server.
- `explain(query, options)` returns the plan the server would run the query with, as text, without running it.
- Update queries (XQuery Update Facility 3.0, `fn:put`, `urdr:delete-document`, `urdr:rename-document`) save their changes before the result comes back, and `documentsChanged` in the result says how many documents they changed.
- Transactions (protocol 1.2): `begin(database)` gives a `Transaction` whose `query`, `storeDocument`, `retrieveDocument` and `deleteDocument` steps (and `stream`) see each other's changes. Nobody else sees them until `commit()` saves them all at once, and `rollback()` throws them away. If another transaction changed a document first, the step rejects with an `UrdrError` whose `isWriteConflict` is true (`urdr:TXN0001`), and the transaction is rolled back, so begin again and retry. Closing the connection rolls back what is still open.
- Creates and drops databases and collections; stores, fetches and deletes documents. Large documents travel in pieces both ways.
- Saves only if nobody changed a document since it was read (decision `conditional-store`): `retrieveDocumentVersioned` (or `retrieveDocumentTextVersioned`) gives the document with its version, `storeDocument(..., { expectedVersion })` stores only if the document is still at that version and resolves with the new one, and `deleteDocument(..., { expectedVersion })` likewise. A conflict rejects with an `UrdrError` whose `isVersionConflict` is true (`urdr:RES0004`). Listings carry each document's `version` too. Versions are opaque strings: compare them for equality only. Against a server older than protocol 1.1, which would ignore the check, the client refuses to send an expected version.

```ts
const { text, version } = await db.retrieveDocumentTextVersioned("dict", "haller/1.xml");
try {
  await db.storeDocument("dict", "haller/1.xml", edit(text), { expectedVersion: version });
} catch (e) {
  if (e instanceof UrdrError && e.isVersionConflict) {
    // Someone else saved meanwhile: reload, merge or ask the user.
  } else throw e;
}
```
- Lists what the user may read: `listDatabases()`, and `listCollection(database, path)` for a collection's sub-collections and documents with their kind, size and times (`path` empty for the top level; decision `listing-requests`).
- Declares and drops full-text indexes (`createFullTextIndex("dict", "haller", "entries", { units: ["//entry"], language: "cs" })`, `dropFullTextIndex`), which `ft:search` in queries then uses ([full-text guide](https://github.com/silencesys/dh--urdr/blob/main/docs/guide/full-text.md)).
- Lists the indexes of a collection, or of every collection a user may read: `listIndexes("dict")` gives each collection's value index state and its full-text indexes as they were declared (decision `list-indexes`).
- Stores and fetches binary resources (protocol 1.6, decision `binary-store`): `storeBinary(database, path, bytesOrText, { mode, expectedVersion })` keeps the bytes exactly as sent, without parsing them, and `retrieve(database, path)` gives `{ data, version, kind }`, where `kind` is `"xml"` or `"binary"`. Both work in a transaction too.
- Describes a document's schema for an editor's suggestions (protocol 1.5, decision `describe-schema`): `describeSchema(database, path, text)` finds the XML Schema or RELAX NG schema the text names, as `validate` does, and gives each element name's children, attributes and the values the schema lists.
- Logs in again without the password (protocol 1.9, decision `login-tokens`): `createToken()` gives a login token valid for an hour, `connect({ ..., token })` logs in with it, and `revokeToken(token)` ends it. A token is also an HTTP API bearer token. Keep it as secret as the password.
- Imports a folder tree, as `urdr import` does: `importPath(client, "./letters", "library", "letters")` in Node.js reads a file or folder from disk, and `client.importFiles(database, collection, entries)` takes the files from anywhere, such as a browser's folder picker. Each sub-folder becomes a sub-collection; XML documents, schemas and stylesheets are stored as XML and XQuery and XPath files byte for byte (`importKind`), other files are skipped, and documents that exist are replaced. Two stores are in flight at a time, a big import runs in bulk mode and compacts at its end, and `onProgress` and `signal` follow and stop it (decision `folder-import`).
- Exports a database, or one collection, into a folder as plain files, as `urdr export` does: `exportPath(client, "library", "", "./library-export")` in Node.js reads everything in one transaction (protocol 1.18), writes names files cannot hold another way (`exportFileName`) and writes `urdr-export.json` last. An import of that folder, with `importPath` or `importFiles`, reads it (`parseManifest`) and gives back the same names and kinds, and declares the full-text and range indexes again (`skipIndexes` leaves them out); collection `"/"` imports into the database's top level. `transaction.listCollection(path)` lists what a transaction sees (decision `xml-export`). In a browser, `exportTo(client, database, collection, sink)` writes the same files into any `ExportSink`, such as a folder the user picked or a zip, as Urðr Studio does.
- Speeds up big imports: `deferValueIndex(database, collection)` turns a collection's value index off while documents are stored, and `buildValueIndexes(database, collection)` builds it in one step at the end (decision `bulk-import`). Queries give the same answers meanwhile, more slowly.
- Manages users, roles and grants (`createUser`, `setPassword`, `createRole`, `addRole`, `grant({ role }, { privilege: "read", database: "dict" })`, `listUsers`, `listRoles` and so on). Any user may call `showPrivileges()` for their own roles and every grant that applies to them, so an app can offer only what they may do. A new password is turned into a SCRAM credential in the client; only that travels, never the password. Passwords need at least 8 characters.
- Backs up databases into the server's backups folder and restores them under a new name (`backupDatabase`, `listBackups`, `restoreDatabase`, `deleteBackup`; decision `database-backup`). A manager of a database may back it up; restoring and deleting backups needs `manage-users`.
- Copies a backup to a folder on the client's machine and uploads such a folder to a server as a new backup, to restore (`downloadBackup` and `uploadBackup` for Node.js, `downloadBackupTo` and `uploadBackupFrom` with a sink or a source of your own anywhere, each step on its own as `backupFiles`, `readBackupFile`, `startBackupUpload`, `writeBackupUpload`, `finishBackupUpload` and `cancelBackupUpload`; protocol 1.19, decision `backup-transfer`). Administrators only.
- Reads the server's request log from a given entry on, so a client can poll it (`readServerLog`; decision `server-log`). Only administrators may read it.
- Lists the server's built-in functions for an editor's completion: `BUILTIN_FUNCTIONS` gives each function's prefix, name, numbers of arguments and the version that added it. It is generated from the server's own function table and checked against it by the test `function_catalog` of `urdr-xq-functions`, so it matches the server built from the same commit.
- Server errors are `UrdrError`s with the W3C or Urdr code (`err:XPST0003`, `urdr:RES0001`), the message and, for query errors, the source span.

## In a browser

Browsers cannot open raw TLS connections, so the client speaks the same protocol over WebSocket on the same port (spec/protocol §1 "WebSocket"). Bundlers such as Vite, webpack or esbuild pick the browser entry point through the `browser` condition of the package's `exports` (or import `@urdr/client/browser` directly); it loads no Node.js module.

```ts
import { connectWebSocket } from "@urdr/client";

const db = await connectWebSocket({ url: "wss://db.example.org:7878", username, password });
console.log(await db.queryJson("//entry/@num/string()", { context: { database: "dict", path: "haller/1.xml" } }));
db.close();
```

- A URL without a path gets `/ratatoskr`, the server's WebSocket endpoint. The browser checks the server's certificate itself, so a server with a self-signed certificate must be trusted by the browser first.
- A browser cannot reach the TLS session's keying material, so the login uses SCRAM-SHA-256 without channel binding. The password still never leaves the client, and the client still checks the server's SCRAM signature; what it loses is the protection against a man in the middle who holds a certificate the browser trusts.
- Everything else is the same `Client`: queries, documents, users. `connectWebSocket` also works in Node.js 22, which has a built-in `WebSocket`.

Still to come (P1-24): transactions, prepared queries.

## Development

The message types in `src/gen` are generated from `spec/protocol/proto`; after changing the schema, run `npm run generate` and commit the result.

- `npm test`: codec against the shared test vectors in `spec/protocol/test-vectors`, and SCRAM against the RFC 7677 example.
- `npm run test:live`: the client against a real server, over TLS and over WebSocket. Build it first with `cargo build -p urdr-server`, or point `URDR_BIN` at a binary.
