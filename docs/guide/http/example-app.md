# Example: a catalog tool in Python

This page puts the rest of this part of the guide together in one small
script: a command-line tool that reads and changes the book catalog in
Urdr over HTTP. It uses only Python and `requests`, so you can run it as
it is, and then move the same calls into a Flask or FastAPI service, a
Jupyter notebook or a batch job.

It has three commands:

| Command | What it does |
| --- | --- |
| `python catalog.py list [AUTHOR]` | Prints the matching books as JSON, one per line, shaped by the query. |
| `python catalog.py page ID FILE` | Writes one book as a web page, rendered by a stored XSLT stylesheet. |
| `python catalog.py price ID PRICE` | Changes one price in the stored catalog. |

And it shows the habits worth keeping in any script:

- **settings from the environment**, and no password in the code;
- **its own user**, with only the rights it needs, logged in **with a
  token**;
- **the certificate always checked**;
- **user input only as variables**, never pasted into query text;
- **a time limit** on every read;
- **retrying write conflicts**, and **clear errors** with their codes.

The same tool in Rust is on
[Example: a catalog tool](../rust/example-app.md), if you want to
compare.

## Before you start

You need a running server ([Getting started](../getting-started.md)),
the `library` database with `books/catalog.xml` from
[Your first database](../first-database.md), and the stylesheet
`xsl/book.xsl` from
[Transforming with XSLT](../rust/xslt.md#a-stylesheet-to-work-with).
Then, as `admin`, make a user for the tool that may read and write
`library` and nothing else:

```
urdr> \create-user catalog-app
urdr> \grant write library to user catalog-app
```

Set up a folder with Python 3.9 or newer:

```sh
mkdir catalog && cd catalog
python3 -m venv .venv && . .venv/bin/activate
pip install requests
```

and save the helper from
[Using Urdr over HTTP](connecting.md#a-small-helper) in it as
`urdr_http.py`.

## The program

Save this as `catalog.py`:

```python
"""catalog: a small command-line tool over the library database."""
import json
import os
import random
import sys
import time

from urdr_http import Urdr, UrdrError

USAGE = """usage:
  python catalog.py list [AUTHOR]    books as JSON, one per line
  python catalog.py page ID FILE     one book as a web page
  python catalog.py price ID PRICE   change a book's price"""

CATALOG = ("library", "books/catalog.xml")


def connect():
    """Logs in with settings from the environment."""
    return Urdr(
        os.environ.get("URDR_URL", "https://localhost:7878"),
        os.environ.get("URDR_USER", "catalog-app"),
        os.environ["URDR_PASSWORD"],
        ca=os.environ.get("URDR_CA") or True,  # a self-signed server.crt, or the system's list
    )


def list_books(db, author=""):
    """Books whose author contains `author`, as JSON shaped by the query."""
    books = db.query(
        """declare variable $author as xs:string external;
           for $b in //book[contains(lower-case(author), lower-case($author))]
           order by $b/@year
           return map {
             "id": string($b/@id), "title": string($b/title),
             "author": string($b/author), "year": xs:integer($b/@year),
             "price": string($b/price)
           }""",
        context=CATALOG,
        variables={"author": author},
        timeout_ms=2000,
    )
    for book in books:
        print(json.dumps(book, ensure_ascii=False))


def page(db, book_id, file):
    """One book rendered by the stored stylesheet xsl/book.xsl."""
    try:
        r = db.request("POST", "/transform", json={
            "stylesheet": {"database": "library", "path": "xsl/book.xsl"},
            "source": {"database": CATALOG[0], "path": CATALOG[1]},
            "parameters": {"id": book_id},
            "timeout_ms": 5000,
        })
    except UrdrError as e:
        if e.code == "err:XTMM9000":  # the stylesheet stopped itself; the message says why
            raise SystemExit(f"catalog: {e.message}")
        raise
    with open(file, "wb") as out:
        out.write(r.content)
    print(f"wrote {file} ({r.headers['Content-Type']})")


def set_price(db, book_id, price):
    """Changes one price in a transaction, retrying write conflicts."""
    update = """declare variable $id external; declare variable $price external;
                replace value of node doc("library/books/catalog.xml")//book[@id = $id]/price
                with $price"""
    variables = {"id": book_id, "price": {"type": "xs:decimal", "value": price}}
    for attempt in range(1, 6):
        tx = db.request("POST", "/databases/library/transactions").json()["id"]
        try:
            r = db.request("POST", "/query", headers={"Urdr-Transaction": tx},
                           json={"query": update, "variables": variables})
            db.request("POST", f"/transactions/{tx}/commit")
        except UrdrError as e:
            db.request("DELETE", f"/transactions/{tx}")  # a conflict has rolled it back already
            if e.code == "urdr:TXN0001" and attempt < 5:
                time.sleep(0.02 * 2 ** attempt * random.random())
                continue
            raise
        changed = r.headers["Urdr-Documents-Changed"]
        print(f"price of {book_id} is now {price} ({changed} document changed)")
        return


def main(args):
    commands = {("list", 0): list_books, ("list", 1): list_books,
                 ("page", 2): page, ("price", 2): set_price}
    command = commands.get((args[0], len(args) - 1)) if args else None
    if command is None:
        print(USAGE, file=sys.stderr)
        return 2
    try:
        db = connect()
    except (UrdrError, OSError) as e:  # OSError: network and certificate errors
        print(f"cannot reach the database: {e}", file=sys.stderr)
        return 3
    try:
        command(db, *args[1:])
        return 0
    except UrdrError as e:
        print(f"catalog: {e}", file=sys.stderr)
        return 1
    finally:
        db.close()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
```

## Running it

```sh
export URDR_PASSWORD='the password of catalog-app'
export URDR_CA=urdr-data/tls/server.crt   # only for a self-signed server
```

```
$ python catalog.py list jane
{"id": "b2", "title": "Pride and Prejudice", "author": "Jane Austen", "year": 1813, "price": "9.99"}

$ python catalog.py page b1 b1.html
wrote b1.html (text/html; charset=utf-8)

$ python catalog.py price b2 7.50
price of b2 is now 7.50 (1 document changed)

$ python catalog.py price b2 abc
catalog: err:FORG0001: $price: 'abc' is not a valid xs:decimal

$ python catalog.py page zz zz.html
catalog: no book zz
```

`URDR_URL` (default `https://localhost:7878`) and `URDR_USER` (default
`catalog-app`) choose another server or user. The exit code is 0 when
the command worked, 1 when it failed, 2 for a wrong command line and 3
when the database could not be reached, so other scripts can tell them
apart.

## What each part does

**Connecting.** `connect` reads the settings from the environment. The
helper logs in once with the password and then uses a token, which it
renews by itself after an hour. Without `URDR_CA` the certificate is
checked against the authorities your system trusts, which is right for
a server with a certificate from Let's Encrypt or your university. An
empty `URDR_CA` counts as unset, and the helper refuses to turn the
check off.

**`list`.** The author typed on the command line reaches the query only
as the variable `$author`, so whatever it contains, it cannot change
the query. The query itself builds the JSON objects with `map { ... }`,
so Python only prints them. The price is a string so that `12.50` stays
`12.50`. `timeout_ms=2000` stops a search that takes too long.

**`page`.** The stylesheet is stored in the database and runs on the
server. The book's id is a stylesheet parameter, passed like a query
variable. When there is no such book, the stylesheet stops itself with
`xsl:message terminate="yes"`, which arrives as `400` with
`err:XTMM9000`, and the tool prints the stylesheet's message.

**`price`.** The new price is sent as an `xs:decimal` written as text,
so `7.50` is exactly 7.50 and not a binary fraction. The update runs in
a transaction and is tried again, up to five times with a growing
pause, if another writer changed the catalog at the same moment
(`409`, `urdr:TXN0001`). A single update query is saved as a whole
anyway; the transaction is there to show where you would add more
steps, such as writing a change log next to the catalog, that must be
saved together with it. A book that does not exist makes the update
fail with `err:XUDY0027` ("the target of replace value of node is
empty").

**Errors.** `UrdrError` carries the code and message of every error
answer, so `main` prints them as the server said them and picks the
exit code. Network and certificate problems are `OSError`s and end in
"cannot reach the database".

**Closing.** `db.close()` ends the token, so it cannot be used after
the script is done.

## Where to go from here

- **A web service.** Make one `Urdr` object when the service starts and
  share it; `requests` reuses the HTTPS connection. Map Urdr's errors to
  your own statuses
  ([as here](errors.md#turning-errors-into-your-own-http-answers)), and
  pass a document's `ETag` on to your users' edit forms for
  [safe saving](documents.md#saving-safely-when-several-people-edit).
- **A notebook.** The helper works the same in Jupyter. Query results
  shaped as maps go straight into `pandas.DataFrame(db.query(...))`.
- **Loading many files** is quicker with `urdr import`
  ([Loading a folder](documents.md#loading-a-folder)).
- **Every route** is in the [HTTP API reference](../../http-api.md).
