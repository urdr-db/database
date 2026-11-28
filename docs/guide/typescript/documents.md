# Storing and fetching documents from TypeScript

This page covers the data itself: making databases and collections,
storing and fetching XML documents and other files, saving safely when
several people edit, grouping changes into transactions, and loading a
whole folder at once.

## How Urdr files your data

Think of a filing cabinet:

- a **database** is the cabinet. Each has its own files on disk, its
  own backups and its own permissions. Queries and transactions that
  change data stay inside one database.
- a **collection** is a drawer, or a folder inside a drawer:
  `letters/1850` is a collection inside `letters`.
- a **document** is one XML file in a collection, named by its path,
  such as `letters/1850/a.xml`. A collection can also hold other files
  (images, PDFs, query files), kept byte for byte: these are **binary
  resources**.

Every document lives in a collection: `x.xml` at the top of a database
is refused with `urdr:RES0003`.

## Databases and collections

```ts
await db.createDatabase("library");
await db.createCollection("library", "books");
await db.createCollection("library", "books/1850"); // its parent must exist

await db.listDatabases();                  // ["library", ...]: those you may read
await db.listCollection("library");        // { collections: ["books"], resources: [] }
await db.listCollection("library", "books");
// { collections: ["books/1850"],
//   resources: [{ name: "catalog.xml", kind: "xml", size: 644,
//                 created: Date, changed: Date, version: "3" }] }

await db.dropCollection("library", "books/1850"); // and everything in it
await db.dropDatabase("library");                 // everything, for good
```

Creating something that exists fails with `urdr:RES0002`, and naming
something that does not exist with `urdr:RES0001`. To make sure a
database exists when your application starts, create it and ignore
`RES0002`:

```ts
async function ensure(step: Promise<void>) {
  try {
    await step;
  } catch (e) {
    if (!(e instanceof UrdrError && e.code === "urdr:RES0002")) throw e;
  }
}
await ensure(db.createDatabase("library"));
await ensure(db.createCollection("library", "books"));
```

`listCollection` shows one level only; collection names in it are full
paths, ready to pass back. Dropping cannot be undone except from a
[backup](../backups.md).

## Storing a document

```ts
const version = await db.storeDocument("library", "books/catalog.xml", xmlText);
```

The content can be a string (sent as UTF-8) or bytes (`Buffer`,
`Uint8Array`). Pass a file's bytes as they are rather than decoding
them yourself: the server reads the file's encoding declaration, so a
file in ISO-8859-1 is stored correctly too. The server checks that it is
well-formed XML (`urdr:DOC0001` otherwise, with the place it stopped)
and stores it. Large documents are sent in pieces by themselves; the
server takes documents up to 512 MiB by default.

The fourth argument chooses what happens when the path is taken:

| `mode` | Path is free | Path is taken |
| --- | --- | --- |
| `"upsert"` (default) | stores | replaces |
| `"create"` | stores | fails, `urdr:RES0002` |
| `"replace"` | fails, `urdr:RES0001` | replaces |

```ts
await db.storeDocument("library", "books/new.xml", "<catalog/>", { mode: "create" });
```

The collection must exist (`urdr:RES0001` otherwise). The document can
be queried as soon as the promise resolves.

## Fetching a document

```ts
const text = await db.retrieveDocumentText("library", "books/catalog.xml"); // string
const bytes = await db.retrieveDocument("library", "books/catalog.xml");    // Uint8Array
```

You get back the document as you stored it, as UTF-8: comments, processing
instructions, CDATA sections and the DOCTYPE come back as written. Only
whitespace inside tags and between top-level nodes may differ. A document
stored in another encoding, such as ISO-8859-1, comes back with
`encoding="UTF-8"` in its XML declaration, so the declaration matches
the bytes you receive and any XML parser reads its accented letters
correctly.

To fetch *part* of a document, use a query instead:
`db.query('doc("library/books/catalog.xml")//book[@id = "b1"]')`. Only
that part travels.

## Deleting a document

```ts
await db.deleteDocument("library", "books/new.xml");
```

A missing document fails with `urdr:RES0001`.

## Saving safely when several people edit

Imagine two editors open the same catalog. Ann saves her change; a
minute later Ben saves his, made on the old copy, and Ann's change is
silently gone. This is the "lost update" problem. Urdr prevents it with
**versions**: each document has a version that changes on every save,
and you can say "save only if it is still the version I read". It is
like a library card that says who borrowed the book last: if it changed
since you looked, you know someone else had it.

```ts
const { text, version } = await db.retrieveDocumentTextVersioned("library", "books/catalog.xml");
const edited = applyUsersChange(text);

try {
  const newVersion = await db.storeDocument("library", "books/catalog.xml", edited, {
    expectedVersion: version,
  });
  // Saved. Keep newVersion for the next save.
} catch (e) {
  if (e instanceof UrdrError && e.isVersionConflict) {
    // Someone saved in between; nothing was stored. Reload, merge, or ask the user.
  } else throw e;
}
```

- `storeDocument` resolves with the new version; a listing gives each
  document's version too (`resource.version`).
- `deleteDocument(db, path, { expectedVersion })` checks the same way.
- A conflict is `urdr:RES0004`; `e.isVersionConflict` is the short way
  to test for it.
- Versions are opaque strings. Compare them only for equality; do not
  parse them or count on their order.

For a web application, put the version in your edit form (or an HTTP
`ETag`) and send it back with the save.

## Changing part of a document

Fetching a whole document to change one value is wasteful. An update
query changes it in place, on the server:

```ts
await db.query(
  `declare variable $id external;
   declare variable $price external;
   replace value of node doc("library/books/catalog.xml")//book[@id = $id]/price with $price`,
  { variables: { id: "b2", price: "8.50" } },
);
```

`insert node`, `delete node`, `rename node` and `replace node` work the
same way. Three functions of Urdr's own change whole documents from a
query: `fn:put(<catalog/>, "library/books/put.xml")` stores a new one,
`urdr:rename-document(from, to)` renames and `urdr:delete-document(path)`
deletes. Each update query is saved as a whole or not at all, and the
result's `documentsChanged` says how many documents it changed. See
[Changing documents](../updates.md) for the update language.

## Transactions: several steps saved together

Sometimes one change needs several steps: store a new book *and* add it
to an index document. If the program stops halfway, the data is left
half-changed. A **transaction** groups the steps so they are saved all
together or not at all. Nobody else sees any of them until you commit.

```ts
const tx = await db.begin("library");
try {
  await tx.storeDocument("books/extra.xml", '<catalog><book id="b4"><title>Emma</title></book></catalog>', {
    mode: "create",
  });
  // Steps see each other's changes: this counts 4 books ...
  await tx.queryJson('count(collection("library/books")//book)');
  // ... while everyone else still sees 3, until the commit.
  await tx.query('insert node <note>added</note> into doc("library/books/extra.xml")/*');
  await tx.commit();
} catch (e) {
  await tx.rollback().catch(() => {}); // it may already be rolled back
  throw e;
}
```

A transaction has the same methods as the client for one database,
without the database argument: `query`, `queryJson`, `stream`,
`storeDocument`, `storeBinary`, `retrieve`, `retrieveDocument`,
`retrieveDocumentText`, `retrieveDocumentVersioned` and
`deleteDocument`. Then `commit()` saves everything, and `rollback()`
throws everything away.

Things to know:

- **Write conflicts.** If another transaction changed the same document
  first, your step fails with `urdr:TXN0001` (`e.isWriteConflict`) and
  your whole transaction is rolled back. Nothing of it was saved, so it
  is safe to run the whole transaction again from the start; see
  [retrying](errors.md#retrying-write-conflicts).
- **One database.** A transaction belongs to the database you began it
  on, and cannot change another one.
- **Keep it short.** A transaction that has no step for 5 minutes is
  rolled back by the server, and later steps fail with `urdr:TXN0003`.
  Do not hold one open while waiting for a person.
- **It belongs to its connection.** Closing the connection, or losing
  it, rolls the transaction back.
- An update query on its own (outside a transaction) is already saved as
  a whole, so you only need a transaction to group several requests.

## Binary files and query files

Files that are not XML, such as cover images, PDFs, or `.xq` query
files, are stored byte for byte, without parsing:

```ts
await db.storeBinary("library", "covers/b1.png", await readFile("b1.png"));
const { data, kind, version } = await db.retrieve("library", "covers/b1.png");
kind; // "binary"
```

`storeBinary` takes the same `mode` and `expectedVersion` options as
`storeDocument`. `retrieve` fetches either kind and says which one it
is. Binary resources show up in listings with `kind: "binary"`, but
queries do not see them: `collection()` holds XML documents only.

## Loading a folder

To load a folder of files from disk, as `urdr import` does:

```ts
import { importPath } from "@urdr/client";

const report = await importPath(db, "./letters", "archive", "letters", {
  onProgress: (p) => console.log(`${p.stored}/${p.total} ${p.path}`),
});
// { stored: 2, collections: 2, skipped: ["README.md"], failed: [], bulk: false, ... }
```

- Each sub-folder becomes a sub-collection, and the collection is
  created if it is missing (its parent must exist).
- Files ending in `.xml`, `.xsd`, `.rng`, `.sch`, `.xsl` or `.xslt` are
  stored as XML; query files (`.xq`, `.xqy`, `.xquery`, `.xql`, `.xqm`,
  `.xpath`, `.xp`) byte for byte; other files are skipped and listed in
  `skipped`. Pass `all: true` to store every other file byte for byte
  too, such as images and PDFs (hidden files and folders, whose names
  start with `.`, are still skipped), or `kind(path)` to decide yourself.
- The `__contents__.xml` files an eXist-db backup has in every folder
  are skipped, since they describe the backup rather than hold content.
- A file that fails (such as malformed XML) does not stop the import; it
  is listed in `failed` with its error.
- Importing the same folder again replaces documents that exist, so it
  brings the database up to date.
- A big import (16 MB of XML or more) switches the collection's value
  index off while it loads and builds it once at the end, which is
  several times faster (`bulk`). It then also compacts the database.
  Set `bulk` and `compaction` to `"always"` or `"never"` to choose.
- `signal` stops it between files.

In a browser, or for files from anywhere else, `db.importFiles(database,
collection, entries)` takes the files as a list of `{ path, size, read }`
entries.

## Exporting a database

To write a database, or one collection, into a folder on disk as plain
files, as `urdr export` does (Node.js; decision `xml-export`):

```ts
import { exportPath, importPath } from "@urdr/client";

const report = await exportPath(db, "archive", "", "./archive-export"); // "" for the whole database
// { documents: 1204, binaries: 3, collections: 12, oneMoment: true, renamed: [...], ... }

// Back, into a new database: "/" is its top level.
await db.createDatabase("archive-restored");
await importPath(db, "./archive-export", "archive-restored", "/");
```

- The folder must be new or empty. Everything is read in one
  transaction, so the export shows the database at one moment
  (`oneMoment`, protocol 1.18).
- Names that files cannot hold are written another way, listed in
  `renamed`; `exportFileName(name, top)` gives the file name for a stored
  name. `urdr-export.json`, written last, maps every file back to its
  stored name and kind.
- An import of the folder, with `importPath` or with `importFiles` in a
  browser, reads `urdr-export.json` and stores each collection and
  resource under its stored name and kind. `parseManifest(text)` reads it
  yourself.
- The manifest also lists each collection's full-text and range indexes
  (`report.indexes` counts them), and the import declares them again once
  the documents are stored (`indexes` in its report). An index of the same
  name the collection has already, declared otherwise, rejects the import
  before anything is stored; `{ skipIndexes: true }` leaves them out.
- To read a database at one moment without writing files, list and fetch
  in a transaction: `tx.listCollection(path)` and `tx.retrieve(path)`.

## Checking a document against a schema

`validate` checks a text against an XML Schema, RELAX NG or Schematron
schema *without* storing it, for example before saving a user's edit:

```ts
const report = await db.validate("archive", "letters/1850/b.xml", draftText, {
  schema: "/archive/letters/letter.xsd", // or leave it out to use the document's own schema hint
});
report.status; // "valid" or "invalid"
for (const issue of report.issues) console.log(issue.path, issue.message);
// "/letter[1]/@n"   "err:FORG0001: 'x' is not a valid xs:integer"
// "/letter[1]/to[1]" "to is not expected here"
```

See [Checking documents against a schema](../validation.md) for how
schemas are found and which kinds are supported.

## Permissions

What you may do depends on the grants of the user you logged in as:
`read` to query, list and fetch; `write` to store, change and delete
documents; `manage` to create and drop collections and indexes and to
back up. A user who creates a database gets `manage` on it. A
missing right fails with `urdr:PERM0001`. A document or collection you
may not read looks to a query as if it did not exist. Anyone may call
`db.showPrivileges()` to see their own roles and grants, so an
application can hide buttons the user could not use anyway.
