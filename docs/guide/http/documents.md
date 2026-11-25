# Storing and fetching documents over HTTP

This page covers the data itself: making databases and collections,
storing and fetching XML documents and other files, saving safely when
several people edit, and grouping changes into transactions.

The examples use the `db` helper from
[Using Urdr over HTTP](connecting.md) in Python. For `curl`, a small
shell function, `ucurl`, keeps them short. It logs in with a password,
which is fine for trying things out; set `URDR_USER` and
`URDR_PASSWORD` first:

```sh
CA=urdr-data/tls/server.crt
BASE=https://localhost:7878/v1
ucurl() { curl --cacert "$CA" -u "$URDR_USER:$URDR_PASSWORD" "$@"; }
```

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
is refused with `400` and `urdr:RES0003`.

The addresses follow the same shape:
`/v1/databases/{database}/collections/{path}` for a collection and
`/v1/databases/{database}/documents/{path}` for a document, where
`{path}` may contain `/`.

## Databases and collections

```sh
ucurl -X PUT    $BASE/databases/library                    # 201: created
ucurl -X PUT    $BASE/databases/library/collections/books  # 201
ucurl           $BASE/databases                            # ["library"]
ucurl           $BASE/databases/library/collections        # ["books"]: every collection
ucurl           $BASE/databases/library/collections/books  # one level, below
ucurl -X DELETE $BASE/databases/library/collections/books  # 204, with everything in it
ucurl -X DELETE $BASE/databases/library                    # 204, everything, for good
```

Creating a database needs a user with the `create-database` right,
such as `admin`. Mind the last two lines: they delete what the others
made.

A collection's listing says what is directly in it:

```json
{"path": "books",
 "collections": [],
 "resources": [{"name": "catalog.xml", "kind": "xml", "size": 643,
                "created": "2026-11-25T11:04:43.634355Z", "changed": "2026-11-25T11:06:09.504533Z",
                "version": "b"}]}
```

With `Accept: application/xml` the same listing comes as XML.

Creating something that exists answers `409` with `urdr:RES0002`, and
naming something that does not exist `404` with `urdr:RES0001`. To
make sure a collection exists when your script starts, create it and
accept `409`:

```python
def ensure(path):
    try:
        db.request("PUT", path)
    except UrdrError as e:
        if e.code != "urdr:RES0002":
            raise

ensure("/databases/library")
ensure("/databases/library/collections/books")
```

Creating a database needs the `create-database` right; creating and
dropping collections needs `manage` on the database. Dropping cannot be
undone except from a [backup](../backups.md).

## Storing a document

A document is stored with `PUT`, and the body is the file:

```sh
ucurl -X PUT -H 'Content-Type: application/xml' \
  --data-binary @catalog.xml $BASE/databases/library/documents/books/catalog.xml
# 204, with the header  ETag: "2"
```

```python
with open("catalog.xml", "rb") as f:
    db.request("PUT", "/databases/library/documents/books/catalog.xml",
               data=f, headers={"Content-Type": "application/xml"})
```

**Always send `Content-Type: application/xml`** (or `text/xml`, or a
type ending in `+xml`) for XML. Any other type, and no type at all,
stores the body as a **binary resource**, byte for byte, which queries
do not see. Python's `requests` sends no type for `data=`, so without
the header your XML would be filed as a binary file. A listing shows
which one you got, as `kind`.

Use `curl --data-binary`, not `-d`: `-d` drops the file's line breaks.
Send a file's bytes as they are rather than decoding them yourself: the
server reads the file's encoding declaration, so a file in ISO-8859-1
is stored correctly too. The server checks that XML is well-formed
(`400` with `urdr:DOC0001` otherwise, with the place it stopped). The
collection must exist (`404` otherwise). Documents can be as large as
the server allows, 512 MiB by default.

`?mode=` chooses what happens when the path is taken:

| `mode` | Path is free | Path is taken |
| --- | --- | --- |
| `upsert` (default) | stores | replaces |
| `create` | stores | fails, `409`, `urdr:RES0002` |
| `replace` | fails, `404`, `urdr:RES0001` | replaces |

## Fetching and deleting

```sh
ucurl $BASE/databases/library/documents/books/catalog.xml       # the XML
ucurl -X DELETE $BASE/databases/library/documents/books/old.xml  # 204
```

An XML document comes back as `application/xml`, as you stored it, in
UTF-8: comments, processing instructions, CDATA sections and the
DOCTYPE come back as written. A binary resource comes back as
`application/octet-stream`. A missing one answers `404`.

To fetch *part* of a document, use a query instead:
`doc("library/books/catalog.xml")//book[@id = "b1"]`. Only that part
travels.

## Saving safely when several people edit

Imagine two editors open the same catalog. Ann saves her change; a
minute later Ben saves his, made on the old copy, and Ann's change is
silently gone. This is the "lost update" problem. Urdr prevents it with
**versions**: each document has a version that changes on every save,
and you can say "save only if it is still the version I read". It is
like a library card that says who borrowed the book last: if it changed
since you looked, you know someone else had it.

Over HTTP the version is the **`ETag`** header, the web's usual name
for it. Every `GET` and successful `PUT` of a document carries it. Send
it back as **`If-Match`** to store or delete only if nobody changed the
document since:

```python
path = "/databases/library/documents/books/catalog.xml"
r = db.request("GET", path)
version = r.headers["ETag"]  # such as '"3"', quotes included
edited = apply_users_change(r.content)

try:
    r = db.request("PUT", path, data=edited,
                   headers={"Content-Type": "application/xml", "If-Match": version})
    version = r.headers["ETag"]  # saved; keep it for the next save
except UrdrError as e:
    if e.code == "urdr:RES0004":
        ...  # someone saved in between; nothing was stored. Reload, merge, or ask the user.
    else:
        raise
```

A conflict answers `412` with `urdr:RES0004`, and a message such as
`document books/catalog.xml changed since version 3 was read: it is now
version 4`. Also:

- The `ETag` comes in double quotes, and `If-Match` takes it the same
  way. Listings give each document's version without quotes, as
  `version`.
- `If-Match: *` stores only if the document exists, and
  `If-None-Match: *` only if it does not; both answer `412` otherwise.
- Versions are opaque. Compare them only for equality; do not parse
  them or count on their order.

## Changing part of a document

Fetching a whole document to change one value is wasteful. An update
query changes it in place, on the server; see
[Running queries](queries.md#changing-data-with-a-query).

## Transactions: several steps saved together

Sometimes one change needs several steps: store a new book *and* add it
to an index document. If the script stops halfway, the data is left
half-changed. A **transaction** groups the steps so they are saved all
together or not at all. Nobody else sees any of them until you commit.

Over HTTP a transaction has an id. You begin it, send each step with
the header `Urdr-Transaction`, and then commit or roll back:

```python
tx = db.request("POST", "/databases/library/transactions").json()["id"]
step = {"Urdr-Transaction": tx}
try:
    db.request("PUT", "/databases/library/documents/books/extra.xml",
               data='<catalog><book id="b4"><title>Emma</title></book></catalog>',
               headers={**step, "Content-Type": "application/xml"})
    # Steps see each other's changes: this counts 4 books ...
    db.query('count(collection("library/books")//book)', transaction=tx)  # [4]
    # ... while everyone else still sees 3, until the commit.
    db.query('count(collection("library/books")//book)')                  # [3]
    db.request("POST", f"/transactions/{tx}/commit")
except Exception:
    db.request("DELETE", f"/transactions/{tx}")  # roll back; fine if it is already over
    raise
```

Document `GET`, `PUT` and `DELETE` on the transaction's database, and
queries, can be steps. Things to know:

- **Write conflicts.** If another transaction changed the same document
  first, your step answers `409` with `urdr:TXN0001`, and your whole
  transaction is rolled back. Nothing of it was saved, so it is safe to
  run the whole transaction again from the start; see
  [retrying](errors.md#retrying).
- **A failed step that changed nothing** (a missing document, a query
  error) leaves the transaction open.
- **One database.** A step on another database answers `400` with
  `urdr:TXN0002`.
- **Keep it short.** HTTP has no connection to end with, so a
  transaction stays open until you commit or roll it back, or until it
  has had no step for 5 minutes; then it is rolled back, and its id
  answers `404` with `urdr:TXN0003`. Do not hold one open while waiting
  for a person.
- **It is yours.** Only the user who began a transaction can use it,
  and a user can have 16 open at once.
- An update query on its own (outside a transaction) is already saved
  as a whole, so you only need a transaction to group several requests.

## Binary files and query files

Files that are not XML, such as cover images, PDFs, or `.xq` query
files, are stored byte for byte with any other content type:

```sh
ucurl -X PUT $BASE/databases/library/collections/covers
ucurl -X PUT -H 'Content-Type: image/png' --data-binary @b1.png \
  $BASE/databases/library/documents/covers/b1.png
```

They come back as `application/octet-stream`, take the same `?mode=`,
`ETag` and `If-Match`, and show up in listings with `kind: "binary"`.
Queries do not see them: `collection()` holds XML documents only.

## Loading a folder

The HTTP API stores one document per request. To load a whole folder,
`urdr import` (or `\import` in the shell) is faster and creates the
collections for you; see [Your first database](../first-database.md).
From a script, a loop does it:

```python
from pathlib import Path

def ensure_collection(database, path):
    """Creates a collection and the ones above it, if missing."""
    parts = path.split("/")
    for n in range(1, len(parts) + 1):
        ensure(f"/databases/{database}/collections/{'/'.join(parts[:n])}")

folder = Path("letters")
for file in sorted(folder.rglob("*.xml")):
    name = "letters/" + file.relative_to(folder).as_posix()  # letters/1850/a.xml
    ensure_collection("archive", name.rsplit("/", 1)[0])
    db.request("PUT", f"/databases/archive/documents/{name}",
               data=file.read_bytes(), headers={"Content-Type": "application/xml"})
```

`ensure` is the function from [above](#databases-and-collections). A
file that is not well-formed stops this loop with `urdr:DOC0001`;
catch `UrdrError` around the `PUT` to note it and go on, as
`urdr import` does.

## Permissions

What you may do depends on the grants of the user you logged in as:
`read` to query, list and fetch; `write` to store, change and delete
documents; `manage` to create and drop collections. A missing right
answers `403` with `urdr:PERM0001`. A document or collection you may
not read looks to a query as if it did not exist.

## Reference

- Every route and header: [HTTP API reference](../../http-api.md).
