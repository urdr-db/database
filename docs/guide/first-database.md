# Your first database

This page walks through one short session: make a database, store a
document, ask it questions, load a whole folder, search the text, give a
colleague read access and reach the same data from a script. Every
command and every answer below was run against a real server; if yours
answers differently, that is a bug worth reporting.

You need a running server and a working shell, as set up in
[Getting started](getting-started.md). The examples assume you started the
server from the folder that holds `urdr-data`, and set the password once:

```sh
export URDR_PASSWORD='a long passphrase'
```

## How Urdr files your data

Think of a filing cabinet:

- a **database** is the cabinet. Each has its own files on disk, its own
  backups and its own permissions;
- a **collection** is a drawer, or a folder inside a drawer. Collections
  nest, like folders on your computer: `letters/1850` is a collection
  inside `letters`;
- a **document** is one XML file in a collection, such as
  `letters/1850/hawthorne.xml`. A collection can also hold other files,
  such as images, kept byte for byte.

Queries are written in **XQuery**, the W3C language for asking questions
of XML. Every XPath expression, such as `//book/title`, is already a
valid XQuery query, so if you know XPath you can start right away.

## 1. Make a database and store a document

Save this as `catalog.xml`:

```xml
<catalog>
  <book id="b1" year="1851"><title>Moby-Dick</title><author>Herman Melville</author><price>12.50</price>
    <blurb>A sailor tells of the captain who hunts the white whale across the oceans.</blurb></book>
  <book id="b2" year="1813"><title>Pride and Prejudice</title><author>Jane Austen</author><price>9.99</price>
    <blurb>Elizabeth Bennet and Mr Darcy misjudge each other, then fall in love.</blurb></book>
  <book id="b3" year="1871"><title>Middlemarch</title><author>George Eliot</author><price>14.00</price>
    <blurb>Lives and marriages in a small English town, told with sharp sympathy.</blurb></book>
</catalog>
```

Open the shell and create a database `library` with a collection `books`,
then store the file in it. Lines starting with `\` are shell commands;
they print nothing when they work.

```
$ urdr shell --ca urdr-data/tls/server.crt
urdr> \create-database library
urdr> \create-collection library books
urdr> \store library books/catalog.xml catalog.xml
```

`\store` takes the database, the document's path inside it, and the file
to read. Storing to a path that exists replaces that document.

## 2. Ask questions of one document

`\context` picks the document that a query starts from, so paths such as
`//book` search it. A query ends with `;` and may span several lines.

```
urdr> \context library books/catalog.xml
urdr> //book[@year < 1860]/title/string();
Moby-Dick
Pride and Prejudice
```

`string()` gives the text instead of the element. Without it you get the
elements themselves:

```
urdr> //book[@id = 'b3']/title;
<title>Middlemarch</title>
```

For anything beyond a path, XQuery's `for … where … order by … return`
works like a loop with a filter and a sort, and can build new XML:

```
urdr> for $b in //book
   ..> order by xs:decimal($b/price) descending
   ..> return <offer title="{$b/title}">{$b/price/string()}</offer>;
<offer title="Middlemarch">14.00</offer>
<offer title="Moby-Dick">12.50</offer>
<offer title="Pride and Prejudice">9.99</offer>
```

`xs:decimal(...)` makes the prices numbers, so they sort as numbers and
not as text.

## 3. Ask for JSON instead of XML

Results come as XML by default. `\format json` switches to JSON, and
XQuery maps and arrays become JSON objects and arrays:

```
urdr> \format json
urdr> array { //book ! map { 'title': string(title), 'year': xs:integer(@year) } };
[
  {
    "title": "Moby-Dick",
    "year": 1851
  },
  {
    "title": "Pride and Prejudice",
    "year": 1813
  },
  {
    "title": "Middlemarch",
    "year": 1871
  }
]
urdr> \format auto
```

Elements come back as JSON objects too, not as XML in a string:
attributes become `@` members and child elements members by name, and
repeated elements become arrays. With `\format json`, `//book[1]` gives:

```json
{
  "book": {
    "@id": "b1",
    "@year": "1851",
    "title": "Moby-Dick",
    "author": "Herman Melville",
    "price": "12.50",
    "blurb": "A sailor tells of the captain who hunts the white whale across the oceans."
  }
}
```

Values stay strings, since XML text has no types. Text mixed with
markup, such as `<p>Read <i>this</i>.</p>`, keeps both the whole text
and the parts in order: `{"p": {"#text": "Read this.", "#content":
["Read ", {"i": "this"}, "."]}}`. The
[serialization page](../xml/serialization.md#xml-as-plain-json) has the
whole mapping.

`auto` goes back to the default: each query's own
`declare option output:method`, or XML.

## 4. Load a whole folder

Real projects have many files. Make a folder `letters` with two
sub-folders:

```sh
mkdir -p letters/1850 letters/1851
cat > letters/1850/hawthorne.xml <<'EOF'
<letter from="Herman Melville" to="Nathaniel Hawthorne" date="1850-08-29">
  <p>I have been reading your book, and the whale book goes on slowly.</p>
</letter>
EOF
cat > letters/1851/hawthorne.xml <<'EOF'
<letter from="Herman Melville" to="Nathaniel Hawthorne" date="1851-11-17">
  <p>I have written a wicked book, and feel spotless as the lamb.</p>
</letter>
EOF
```

From the system prompt (leave the shell with `\q`, or use a second
terminal), import the folder into a collection `letters`:

```
$ urdr import --ca urdr-data/tls/server.crt ./letters library letters
stored 2 documents, created 3 collections, skipped 0 files, 0 failed
```

Each sub-folder became a sub-collection: `letters`, `letters/1850` and
`letters/1851`. Schemas, stylesheets and XQuery files in the folder are
stored too; other files, such as a README, are skipped (`--all` keeps
them, byte for byte). Running the
same import again replaces the documents, so you can re-import after
editing the files. In Studio, **Upload folder** in a collection does the
same; the TypeScript client has `importFiles`, and `importPath` in
Node.js.

## 5. Query many documents at once

`collection('library/letters')` gives every document in that collection
and the ones below it; `doc('library/books/catalog.xml')` gives one
document by its path. Neither needs `\context`.

```
urdr> \context off
urdr> for $l in collection('library/letters')//letter
   ..> return $l/@date || ': ' || normalize-space($l/p);
1850-08-29: I have been reading your book, and the whale book goes on slowly.
1851-11-17: I have written a wicked book, and feel spotless as the lamb.
urdr> count(collection('library')//book);
3
```

`collection('library')` is the whole database. Queries can mix
documents freely, for example to find the letters written in a year when
a book in the catalogue came out:

```
urdr> for $l in collection('library/letters')//letter
   ..> let $year := substring($l/@date, 1, 4)
   ..> where doc('library/books/catalog.xml')//book[@year = $year]
   ..> return document-uri(root($l));
/library/letters/1851/hawthorne.xml
```

[Searching collections](collections.md) explains which lookups across
collections stay fast.

## 6. Search the text

`ft:search` finds nodes containing words, best match first, and
`ft:snippet` shows the matching words in context, marked with `<mark>`.
Case and accents are ignored, and `OR`, `AND`, `NOT` and `"phrases"` work
as in a web search:

```
urdr> for $hit in ft:search(collection('library')//(blurb | p), 'whale OR book')
   ..> return ft:snippet($hit, 'whale OR book');
<snippet>I have been reading your <mark>book</mark>, and the <mark>whale</mark> <mark>book</mark> goes on slowly.</snippet>
<snippet>I have written a wicked <mark>book</mark>, and feel spotless as the lamb.</snippet>
<snippet>A sailor tells of the captain who hunts the white <mark>whale</mark> across the oceans.</snippet>
```

This works on any nodes without setup. For large collections you declare
a full-text index, which makes the search read only the documents with
hits; see [Full-text search](full-text.md) for the index and its
language options.

## 7. Change data

Urdr cannot change part of a document from a query yet: the XQuery
Update statements (`insert node`, `replace value of node`, `delete node`)
are not supported, and give a syntax error. Until they arrive, change the
file and store it again:

```
urdr> \store library books/catalog.xml catalog.xml
urdr> \delete library letters/1850/hawthorne.xml
```

`\get library books/catalog.xml` prints a stored document, and
`\get library books/catalog.xml copy.xml` saves it to a file.

## 8. Let someone else read the data

Users get rights through **roles**: a role is a named bundle of rights,
such as "may read `library`", and a user gets every right of their
roles. Make a role `readers`, let it read `library`, and give it to a new
user `ada`:

```
urdr> \create-role readers
urdr> \grant read library to role readers
urdr> \create-user ada
New password for ada:
Again:
urdr> \add-role ada readers
urdr> \users
admin: roles admin
ada: roles readers
```

Ada can now log in with `urdr shell --user ada --ca …` and query
`library`, but not change it or create databases:

```
urdr> \create-database scratch
urdr:PERM0001: user ada may not create databases
```

[Users, security and limits](security.md) lists every right.

## 9. Use it from a script

The same port answers HTTP, so any language can reach Urdr. With `curl`,
a query is a small JSON request; the answer is a JSON array with one
member per result:

```sh
CA=urdr-data/tls/server.crt
curl --cacert $CA -u "admin:$URDR_PASSWORD" \
  -H 'Content-Type: application/json' \
  -d '{"query": "declare variable $y external; //book[@year < $y]/title/string()",
       "context": {"database": "library", "path": "books/catalog.xml"},
       "variables": {"y": 1860}}' \
  https://localhost:7878/v1/query
```

```json
["Moby-Dick","Pride and Prejudice"]
```

Elements in the answer come back as plain JSON objects, as with
`\format json` above. Two options in the address change that:
`?arrays=book,author` makes elements with those names arrays even when
only one occurs, so a script can always read `book[0]`, and `?json=w3c`
gives each element as a string of its XML instead (see the
[HTTP API reference](../http-api.md)).

A query can also make a whole page or file rather than a list of
results: an HTML report, plain text, a CSV export. Add `?output=raw` to
the address, and the answer is the result written out the way the query
itself declares, with the matching type (`text/html` for
`declare option output:method "html"`, `text/plain` for `"text"`,
`application/xml` when the query declares nothing):

```sh
curl --cacert $CA -u "admin:$URDR_PASSWORD" \
  -H 'Content-Type: application/json' \
  -d '{"query": "declare namespace output = \"http://www.w3.org/2010/xslt-xquery-serialization\"; declare option output:method \"html\"; <html><body><h1>{count(collection(\"library/books\")//book)} books</h1></body></html>"}' \
  'https://localhost:7878/v1/query?output=raw'
```

Without `?output=raw` nothing changes. The details, including the
headers that keep a browser from running scripts in such a page, are in
the [HTTP API reference](../http-api.md).

Pass user input as `variables`, as here, never by pasting it into the
query text: that keeps a stray quote in the input from changing the
query. Storing a document is a `PUT`:

```sh
curl --cacert $CA -u "admin:$URDR_PASSWORD" -X PUT \
  -H 'Content-Type: application/xml' --data-binary @catalog.xml \
  https://localhost:7878/v1/databases/library/documents/books/catalog.xml
```

The [HTTP API reference](../http-api.md) has every route, and how to use
a token instead of sending the password with each request. Programs in
Rust or TypeScript can use the clients instead (`urdr-client`,
`clients/typescript`).

## 10. See how a query runs

`\explain` shows the plan a query would run with, without running it.
An `IndexScan` line means an index answers that step instead of a walk
through every node:

```
urdr> \context library books/catalog.xml
urdr> \explain //book[@id = 'b2']/title
Path
  Filter
    IndexScan #0 path-index //book
      Value-index @id equal to
        Literal xs:string "b2"
    GeneralComparison =
      AxisStep attribute::id
      Literal xs:string "b2"
  AxisStep child::title
```

`\timing on` prints how long each query took. [Indexes](indexes.md)
explains which indexes exist and which are automatic.

## Cleaning up

`\drop-database library` removes the database with everything in it.
Take a backup first if you might want it back; see
[Backups and restore](backups.md).

## Where to go next

- [What works today](what-works.md): which features you can use, and from
  which tool.
- [`docs/shell.md`](../shell.md): every shell command and option,
  including running statements from a file with `-f`.
- [Configuration reference](configuration.md): ports, memory, limits.
