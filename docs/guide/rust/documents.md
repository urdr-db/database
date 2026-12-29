# Storing and fetching documents from Rust

This page covers the data itself: making databases and collections,
storing and fetching XML documents and other files, saving safely when
several people edit, grouping changes into transactions, loading a
whole folder at once, and the administrative calls (indexes, backups,
the log).

It assumes a connection `db` as made in [Connecting](connecting.md).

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

```rust
db.create_database("library").await?;
db.create_collection("library", "books").await?;
db.create_collection("library", "books/1850").await?; // its parent must exist

db.list_databases().await?; // ["library", ...]: those you may read

let top = db.list_collection("library", "").await?;
top.collections; // ["books"]
let books = db.list_collection("library", "books").await?;
books.collections; // ["books/1850"]
for r in &books.resources {
    println!("{} {:?} {} bytes, version {}", r.name, r.kind(), r.size, r.version);
    // catalog.xml Xml 643 bytes, version 4
}

db.drop_collection("library", "books/1850").await?; // and everything in it
db.drop_database("library").await?;                 // everything, for good
```

Creating something that exists fails with `urdr:RES0002`, and naming
something that does not exist with `urdr:RES0001`. To make sure a
database exists when your program starts, create it and ignore
`RES0002`:

```rust
use urdr_client::ClientError;

fn exists_ok(r: Result<(), ClientError>) -> Result<(), ClientError> {
    match r {
        Err(e) if e.code() == Some("urdr:RES0002") => Ok(()),
        other => other,
    }
}

exists_ok(db.create_database("library").await)?;
exists_ok(db.create_collection("library", "books").await)?;
```

`list_collection` shows one level only; collection names in it are full
paths, ready to pass back. Each resource also carries
`created_unix_micros` and `changed_unix_micros`. Dropping cannot be
undone except from a [backup](#backups).

## Storing a document

```rust
use urdr_client::v1::StoreMode;

let xml = std::fs::read("catalog.xml")?;
let version = db.store_document("library", "books/catalog.xml", StoreMode::Upsert, &xml).await?;
```

The content is bytes. Pass a file's bytes as they are rather than
decoding them yourself: the server reads the file's encoding
declaration, so a file in ISO-8859-1 is stored correctly too. A
`String` works as well: `text.as_bytes()`. The server checks that it is
well-formed XML (`urdr:DOC0001` otherwise, with the place it stopped)
and stores it. Large documents are sent in pieces by themselves; the
server takes documents up to 512 MiB by default.

The mode chooses what happens when the path is taken:

| `mode` | Path is free | Path is taken |
| --- | --- | --- |
| `StoreMode::Upsert` | stores | replaces |
| `StoreMode::Create` | stores | fails, `urdr:RES0002` |
| `StoreMode::Replace` | fails, `urdr:RES0001` | replaces |

The collection must exist (`urdr:RES0001` otherwise). The document can
be queried as soon as the call returns. It returns the document's new
**version**, used for safe saving below.

## Fetching a document

```rust
let bytes = db.retrieve_document("library", "books/catalog.xml").await?; // Vec<u8>
let text = String::from_utf8_lossy(&bytes);
```

You get back the document as you stored it, as UTF-8: comments,
processing instructions, CDATA sections and the DOCTYPE come back as
written. Only whitespace inside tags and between top-level nodes may
differ. A document stored in another encoding, such as ISO-8859-1,
comes back with `encoding="UTF-8"` in its XML declaration, so the
declaration matches the bytes you receive.

To fetch *part* of a document, use a query instead:
`doc("library/books/catalog.xml")//book[@id = "b1"]`. Only that part
travels.

## Deleting a document

```rust
db.delete_document("library", "books/new.xml").await?;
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

```rust
let (bytes, version) = db.retrieve_document_versioned("library", "books/catalog.xml").await?;
let edited = apply_users_change(&bytes);

match db
    .store_document_if("library", "books/catalog.xml", StoreMode::Replace, &edited, Some(&version))
    .await
{
    Ok(new_version) => { /* Saved. Keep new_version for the next save. */ }
    Err(ClientError::Server(e)) if e.is_version_conflict() => {
        // Someone saved in between; nothing was stored. Reload, merge, or ask the user.
    }
    Err(e) => return Err(e),
}
```

- `store_document` and `store_document_if` return the new version; a
  listing gives each document's version too (`resource.version`).
- `delete_document_if(database, path, Some(&version))` checks the same
  way.
- A conflict is `urdr:RES0004`; `ServerError::is_version_conflict()`
  is the short way to test for it. The message says which version it
  is now.
- `None` as the expected version saves without checking, as
  `store_document` does.
- Versions are opaque strings. Compare them only for equality; do not
  parse them or count on their order.

For a web service, put the version in your edit form (or an HTTP
`ETag`) and send it back with the save.

## Changing part of a document

Fetching a whole document to change one value is wasteful. An update
query changes it in place, on the server; see
[Running queries](queries.md#changing-data-with-a-query):

```rust
db.query(&Query::new(
    r#"replace value of node doc("library/books/catalog.xml")//book[@id = "b2"]/price with "8.99""#,
))
.await?;
```

`insert node`, `delete node`, `rename node` and `replace node` work the
same way. Three functions of Urdr's own change whole documents from a
query: `fn:put(<catalog/>, "library/books/put.xml")` stores a new one,
`urdr:rename-document(from, to)` renames and `urdr:delete-document(path)`
deletes. Each update query is saved as a whole or not at all. See
[Changing documents](../updates.md) for the update language.

## Transactions: several steps saved together

Sometimes one change needs several steps: store a new book *and* add it
to an index document. If the program stops halfway, the data is left
half-changed. A **transaction** groups the steps so they are saved all
together or not at all. Nobody else sees any of them until you commit.

```rust
let mut tx = db.begin("library").await?;
let steps = async {
    tx.store_document("books/extra.xml", StoreMode::Create, br#"<catalog><book id="b4"><title>Emma</title></book></catalog>"#)
        .await?;
    // Steps see each other's changes: this counts 4 books ...
    tx.query(&Query::new(r#"count(collection("library/books")//book)"#)).await?;
    // ... while everyone else still sees 3, until the commit.
    tx.query(&Query::new(r#"insert node <note>added</note> into doc("library/books/extra.xml")/*"#))
        .await?;
    Ok::<_, ClientError>(())
}
.await;
match steps {
    Ok(()) => tx.commit().await?,
    Err(e) => {
        let _ = tx.rollback().await; // it may already be rolled back
        return Err(e);
    }
}
```

`db.begin(database)` returns a `Transaction`, which has the same
methods as the client for one database, without the database argument:
`query`, `query_stream`, `store_document`, `store_document_if`,
`store_binary_if`, `retrieve`, `retrieve_document`,
`retrieve_document_versioned`, `delete_document` and
`delete_document_if`. Then `commit()` saves everything, and
`rollback()` throws everything away. Both take the transaction by
value, so it cannot be used afterwards.

Things to know:

- **Write conflicts.** If another transaction changed the same document
  first, your step fails with `urdr:TXN0001` and your whole transaction
  is rolled back. Nothing of it was saved, so it is safe to run the
  whole transaction again from the start; see
  [retrying](errors.md#retrying-write-conflicts).
- **One database.** A transaction belongs to the database you began it
  on, and cannot change another one (`urdr:TXN0002`).
- **Keep it short.** A transaction that has no step for 5 minutes is
  rolled back by the server, and later steps fail with `urdr:TXN0003`.
  Do not hold one open while waiting for a person.
- **It belongs to its connection.** Closing the connection, or losing
  it, rolls the transaction back.
- **It borrows the client.** While the `Transaction` lives, the client
  cannot send other requests, so steps cannot slip out of it by
  mistake. Dropping a `Transaction` without `commit` or `rollback`
  leaves it open on the server until the idle timeout;
  `db.transaction(id, database)` picks it up again by its `tx.id()`.
- An update query on its own (outside a transaction) is already saved as
  a whole, so you only need a transaction to group several requests.

## Binary files and query files

Files that are not XML, such as cover images, PDFs, or `.xq` query
files, are stored byte for byte, without parsing:

```rust
db.create_collection("library", "covers").await?;
db.store_binary_if("library", "covers/b1.png", StoreMode::Upsert, &std::fs::read("b1.png")?, None)
    .await?;
let got = db.retrieve("library", "covers/b1.png").await?;
got.kind; // v1::ResourceKind::Binary
got.data; // the bytes, exactly as stored
```

`store_binary_if` takes a mode and an expected version like
`store_document_if` (pass `None` to skip the check). `retrieve` fetches
either kind and says which one it is, with the version
(`got.version`). An XML document and a binary resource share one name
space, so either may replace the other. Binary resources show up in
listings with the kind `Binary`, but queries do not see them:
`collection()` holds XML documents only.

## Loading a folder

To load a folder of files from disk, as `urdr import` does (it uses this
very method):

```rust
use std::path::Path;

let report = db.import(Path::new("./letters"), "archive", "letters").await?;
println!("{} stored, {} collections", report.stored, report.collections);
for path in &report.skipped { println!("skipped {}", path.display()); }
for (path, e) in &report.failed { println!("failed {}: {e}", path.display()); }
```

- Each sub-folder becomes a sub-collection, and the collection is
  created if it is missing (its parent must exist).
- Files ending in `.xml`, `.xsd`, `.rng`, `.sch`, `.xsl` or `.xslt` are
  stored as XML; query files (`.xq`, `.xqy`, `.xquery`, `.xql`, `.xqm`,
  `.xpath`, `.xp`) byte for byte; other files, and symbolic links, are
  skipped and listed in `skipped`. `urdr_client::import_kind(path)`
  tells you in advance what happens to a file. With
  `files: ImportFiles::All` (below), every other file is stored byte for
  byte too, such as images and PDFs; hidden files and folders (names
  starting with `.`) are still skipped.
- The `__contents__.xml` files an eXist-db backup has in every folder
  are skipped, since they describe the backup rather than hold content.
- A file that fails (such as malformed XML) does not stop the import; it
  is listed in `failed` with its error. Only a lost connection, or a
  source that cannot be read at all, ends it with an `Err`.
- Importing the same folder again replaces documents that exist, so it
  brings the database up to date.
- A big import (16 MiB of XML or more) switches the collection's value
  index off while it loads and builds it once at the end, which is
  several times faster (`report.bulk`). It then also compacts the
  database (`report.compacted`). Both need `manage` on the database;
  without it, the server builds the index later by itself
  (`report.build_left_to_server`).

To choose those steps yourself, use `import_with`:

```rust
use urdr_client::{Bulk, Compaction, ImportFiles, ImportOptions};

let report = db
    .import_with(
        Path::new("./letters"),
        "archive",
        "letters",
        ImportOptions {
            compaction: Compaction::Never,
            bulk: Bulk::Always,
            files: ImportFiles::All,
        },
    )
    .await?;
```

The import sends the next document while the server stores the last
one, so it is about as fast as the server can store. There is no
progress callback; for a progress bar, store the files yourself with
`store_document`.


## Exporting a database

To write a database, or one collection, into a folder as plain files, as
`urdr export` does (it uses this very method; decision `xml-export`):

```rust
let report = db.export("archive", "", Path::new("./archive-export")).await?; // "" for the whole database
println!("{} documents, {} binary resources", report.documents, report.binaries);
for (stored, file) in &report.renamed { println!("{stored} written as {file}"); }

// Back, into a new database: "" is its top level.
db.create_database("archive-restored").await?;
db.import(Path::new("./archive-export"), "archive-restored", "").await?;
```

- The folder must be new or empty. Everything is read in one
  transaction, so the export shows the database at one moment
  (`report.one_moment`, protocol 1.18).
- Names that files cannot hold are written another way
  (`urdr_client::export_file_name`); `urdr-export.json`, written last,
  maps every file back to its stored name and kind, and `import` reads it.
  `urdr_client::read_manifest(folder)` reads it yourself.
- The manifest also lists each collection's full-text and range indexes
  (`report.indexes` counts them), and `import` declares them again once
  the documents are stored (`ImportReport::indexes`). An index of the same
  name the collection has already, declared otherwise, fails the import
  before anything is stored; `ImportOptions { skip_indexes: true, .. }`
  leaves them out.
- To read a database at one moment without writing files, list and fetch
  in a transaction: `tx.list_collection(path)` and `tx.retrieve(path)`.

## Checking a document against a schema

`validate` checks a text against an XML Schema, RELAX NG or Schematron
schema *without* storing it, for example before saving a user's edit:

```rust
use urdr_client::v1::ValidationStatus;

let report = db
    .validate("archive", "letters/1850/b.xml", &draft, "/archive/letters/letter.xsd")
    .await?; // "" as the schema uses the document's own schema hint
match report.status() {
    ValidationStatus::Valid => {}
    ValidationStatus::Invalid => {
        for issue in &report.issues {
            println!("{} {}", issue.path, issue.message);
            // "/letter[1]/to[1]" "to is not expected here"
        }
    }
    _ => println!("nothing checked: {}", report.note), // no schema named or found
}
```

`describe_schema` with the same arguments returns what the schema
allows for each element (children, attributes and values), for
editors that suggest what to type. See
[Checking documents against a schema](../validation.md) for how schemas
are found, which kinds are supported, and the schema sites an
administrator manages with `list_schemas`, `add_schema_site` and the
calls next to it.

## Permissions

What you may do depends on the grants of the user you logged in as:
`read` to query, list and fetch; `write` to store, change and delete
documents; `manage` to create and drop collections and indexes and to
back up. A user who creates a database gets `manage` on it. A missing
right fails with `urdr:PERM0001`, for example "user catalog-app may not
create databases". A document or collection you may not read looks to
a query as if it did not exist. Anyone may call `db.privileges()` to
see their own roles and grants, so a program can hide what the user
could not do anyway.

Administrators manage users and roles with `create_user`,
`set_password`, `drop_user`, `create_role`, `add_role`, `grant`,
`revoke`, `list_users` and `list_roles`; see the
[reference](reference.md#users-roles-and-grants).

## Indexes

Urdr keeps its path and value indexes up to date by itself. What you
can add or switch, from Rust as from the shell:

- `create_fulltext_index(v1::CreateFullTextIndex { .. })` declares a
  full-text index on a collection; see [Full-text search](../full-text.md)
  for what each field (`units`, `inline`, `skip`, `language`, `lemmas`)
  does.
- `create_range_index(v1::CreateRangeIndex { .. })` declares a range
  index, and `set_value_index(database, collection, on)` turns a
  collection's value index off or on; see [Indexes](../indexes.md).
- `list_indexes(database, collection)` lists what a collection has
  (`""` for every collection of the database).

## Backups

```rust
let backup = db.backup_database("library").await?;   // backup.id, backup.bytes, ...
let all = db.list_backups("library").await?;          // oldest first
db.restore_database("library", &backup.id, "library-restored").await?;
db.delete_backup("library", &backup.id).await?;
```

A backup is a packed copy of the database kept in the server's data
directory. A restore always makes a *new* database; to put a backup in
place of the old one, drop that first. Backing up needs `manage` on the
database; restoring and deleting need the `admin` role. See
[Backups and restore](../backups.md).

## Running the server

`compact_database(name)` shrinks a database's files and needs `manage`
on it ([Compaction and disk space](../compaction.md)).
`check_indexes(name)` compares every index with the documents and
returns what does not match, `problem_count` 0 when all is well; it needs
`manage` too ([Checking the indexes](../indexes.md#checking-the-indexes)). For users with
the `admin` role, `read_server_log(after, limit)` reads the request log,
and `read_metrics()` the server's counters
([Monitoring a server](../monitoring.md)).
