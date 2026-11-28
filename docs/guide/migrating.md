# Coming from eXist-db or BaseX

This page is for people who keep XML in eXist-db or BaseX and want to try
Urdr. Standard XQuery 3.1 moves over as it is. What needs changing is
what each database adds around it: paths, extension modules, update
syntax, full-text calls, and how you load data and reach the server.

Urdr does not try to imitate either database's interfaces (decision 5 in
[the decision log](../decisions.md)), so the sections below say for each
difference what to write instead. Every Urdr behaviour named here was
checked against Urdr 0.4.0.

## How data is filed

| | eXist-db | BaseX | Urdr |
| --- | --- | --- | --- |
| Top level | one tree under `/db` | many databases | many **databases** |
| Inside | collections and sub-collections | documents with paths | **collections** and sub-collections |
| A document | `/db/edition/letters/a.xml` | `edition/letters/a.xml` in database `edition` | `letters/a.xml` in database `edition` |
| Non-XML files | binary resources | binary (raw) resources | binary resources |

A database in Urdr is a separate unit with its own files, backups and
permissions, and a query or transaction that changes data stays inside
one database. An eXist-db installation where every project lives under
`/db` usually becomes one Urdr database per project. Every document
lives in a collection: a document directly at the top of a database is
refused.

## Paths in `doc()` and `collection()`

The first step of the path names the database, as in BaseX:

```xquery
doc("edition/letters/a.xml")          (: database edition, collection letters :)
collection("edition/letters")         (: every document there and below :)
collection("edition")                 (: the whole database :)
```

A leading `/` is allowed too: `doc("/edition/letters/a.xml")` is the
same document, and `document-uri()` gives that form back. More on both
functions is in [Searching collections](collections.md).

eXist-db paths need `/db` removed. `doc("/db/edition/letters/a.xml")`
looks for a database called `db` and fails with `err:FODC0002`
(`database "db" does not exist, or you may not read it`). A search and
replace of `"/db/` with `"/` in your queries is usually all it takes.

## Extension modules

Urdr predeclares only the standard prefixes (`fn`, `xs`, `math`, `map`,
`array` and so on), its own `ft`, `validate`, `xpath` and `urdr`, and
`file` for the EXPath File Module ([Functions](functions.md)). The other
modules of eXist-db and BaseX are not there, and neither are the other
EXPath modules either ships:

| Call | Answer in Urdr |
| --- | --- |
| `xmldb:store(...)`, `util:eval(...)`, `db:open(...)` | `err:XPST0081`: the prefix is not declared |
| The same with the EXPath namespace declared, such as `http:send-request` | `err:XPST0017`: no such function |
| `file:temp-dir()`, `file:current-dir()` and the temporary-file functions | `err:XPST0017`: no such function |
| `declare option exist:serialize ...`, `declare option db:chop ...` | `err:XPST0081` |

What to use instead:

| You used | In Urdr |
| --- | --- |
| `xmldb:store`, `db:add`, `db:put` | `fn:put($node, "edition/letters/b.xml")`, or store the file from a client or over HTTP |
| `xmldb:remove`, `db:delete` | `urdr:delete-document("/edition/letters/b.xml")`, or delete it from a client or over HTTP |
| `xmldb:create-collection`, `db:create` | the shell, a client or the HTTP API; see [Your first database](first-database.md) |
| `util:eval`, `xquery:eval` | `xpath:evaluate($string)` for an XPath expression ([Functions](functions.md)); for XQuery, build the query in your program and pass values as external variables |
| `transform:transform`, `xslt:transform` | the standard `fn:transform` ([Running XSLT stylesheets](xslt.md)) |
| `validation:validate`, BaseX's `validate:xsd`, `validate:rng` | XML Schema with the standard `import schema` and `validate { }`; RELAX NG and Schematron with Urdr's `validate:rng` and `validate:schematron` ([Checking documents against a schema](validation.md)) |
| `exist:serialize`, `output:` options | standard serialization: `declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";` and `declare option output:method "json";` |
| `file:read-text`, `file:list`, `file:exists` and the other EXPath File functions that read | the same functions, in an opened folder: see [Files and the network](#files-and-the-network) below |
| `doc("/path")` (BaseX) | `doc("file:///path")` in an opened folder |
| `file:write` and the other EXPath File functions that write | the same functions, in a folder opened for writing (`--allow-folder-write`) |
| `http:`, `proc:` | nothing yet: see [Files and the network](#files-and-the-network) below |

Before moving a whole application, search its queries for these
prefixes; each hit needs one of the changes above.

### Files and the network

eXist-db and BaseX let queries read files and fetch web pages. In Urdr,
a query reads a file only when the server opens its folder
(`--allow-folder`) and the user holds the `files` grant (see [Users,
security and limits](security.md#reading-files-in-queries)). Then the
standard functions work on `file:` URIs:

```xquery
doc("file:///srv/tei/a.xml"), unparsed-text("file:///srv/tei/notes.txt"),
json-doc("file:///srv/tei/config.json")
```

Two differences to watch for:

- **Write `file:` URIs, not bare paths.** BaseX reads `doc("/srv/tei/a.xml")`
  from the disk; in Urdr that names the stored database `srv`. Change
  such calls to `doc("file:///srv/tei/a.xml")`.
- **EXPath `file:` works, and `http:` is not there yet.**
  `file:read-text`, `file:list`, `file:exists` and the other reading
  functions work in opened folders, with absolute paths only (a relative
  path gives `file:is-relative`, because the server's working folder
  means nothing to a query). `file:write` and the other writing
  functions work only in folders opened with `--allow-folder-write`;
  folders opened with `--allow-folder` are read-only, which BaseX and
  eXist-db do not distinguish. `http:send-request` answers
  `err:XPST0017` for now. To fetch from the web, use `doc`,
  `unparsed-text` and `json-doc`, which fetch `https:` addresses from
  hosts the server opens
  (`--allow-host`, with the `network` grant; see [Fetching from hosts in
  queries](security.md#fetching-from-hosts-in-queries)). Plain `http:`
  works only for a host the server lists as `http://name`.

### Your own library modules

Library modules stored in the database work as in eXist-db: store the
`.xqm` files in a collection and import them with `at` ([Library
modules](modules.md)). Three things change.

- **Locations.** Write `/database/path`, as for `doc()`: eXist-db's
  `xmldb:exist:///db/apps/edition/modules/text.xqm` or
  `/db/apps/edition/modules/text.xqm` becomes, say,
  `/edition/modules/text.xqm`. `xmldb:` locations are refused with
  `err:XQST0059`. Relative locations inside a module (`at "util.xqm"`)
  keep working unchanged, so a module folder that keeps its layout needs
  no edits.
- **Loading the files.** `urdr import ./modules edition modules`
  stores every `.xqm`, `.xql` and `.xq` file as
  text, sub-folders as sub-collections. BaseX modules installed in its
  repository (`REPO INSTALL`) are found by namespace alone; in Urdr they
  need an `at` location pointing at where you stored them.
- **Who may load them.** A module runs with the rights of whoever runs
  the query, so Urdr loads it only if everyone who may write to its
  collection already holds all of that person's privileges. eXist-db's
  usual layout, an application under `/db/apps` that only an
  administrator changes and users only read, fits this as it is. If a
  developer account writes the modules, it needs every privilege of the
  users who run them, and an administrator's own queries cannot import
  them ([who may load a module](modules.md#who-may-load-a-module)).
  eXist-db's execute bit and setuid modules have no counterpart: modules
  always run as the caller.

Modules that call eXist-db or BaseX extension functions (above) still
fail where those functions are called.

## Updates: XQuery Update instead of `update insert`

eXist-db has its own update syntax, older than the W3C standard and
different from it. Urdr only has the standard, **XQuery Update**, which
BaseX also uses, so BaseX update queries need no change. eXist-db's
`update insert <x/> into ...` fails with `err:XPST0003`. The
translation:

| eXist-db | XQuery Update (Urdr, BaseX) |
| --- | --- |
| `update insert $new into $target` | `insert node $new into $target` |
| `update insert $new following $target` | `insert node $new after $target` |
| `update insert $new preceding $target` | `insert node $new before $target` |
| `update replace $old with $new` | `replace node $old with $new` |
| `update value $node with "x"` | `replace value of node $node with "x"` |
| `update delete $node` | `delete node $node` |
| `update rename $node as "name"` | `rename node $node as "name"` |

XQuery Update applies every change of a query together when the query
ends, so the query cannot read back its own changes, and an expression
that both changes and returns data fails with `err:XUST0001`. Split
work that depends on an earlier change into two queries, and use a
transaction to save them together ([Changing documents](updates.md)).

## Full-text search

eXist-db's `ft:query` with Lucene becomes `ft:search`; the query syntax
(`AND`, `*`, quotes, `~`) mostly carries over, and XML queries
(`<query><near>...`) do not. The [table in the full-text
tutorial](tutorials/full-text-search.md#coming-from-exist-db) lists each
call. BaseX's W3C syntax, `contains text`, works in Urdr as well, without
an index ([XQuery Full Text](../query/xquery-full-text.md)); `ft:search`
is the call that uses Urdr's full-text index.

## Indexes

eXist-db configures indexes in `collection.xconf` files; BaseX with
database options. Urdr keeps a path index and a value
index for every collection without any setup, and you declare range and
full-text indexes on a collection from Studio, the shell or a client
([Indexes](indexes.md)). `collection.xconf` files mean nothing to Urdr:
if you import them, they are stored as ordinary documents.

## Users and permissions

Users are not moved over: create them again in Urdr, each with a new
password. Urdr has no owners or Unix-style mode bits as eXist-db does.
It has **grants**: `read`, `write` or `manage` on a database or
collection, given to a user or to a role:

```
urdr> \create-user ada
urdr> \grant write edition/letters to user ada
```

A grant on a collection covers what is below it. See
[Users, security and limits](security.md#users-roles-and-grants).

## Moving the data

The way out is the same as the way in: `urdr export` writes a database
as a folder of plain XML files, exactly as stored, which eXist-db's and
BaseX's own imports load too ([Exporting as plain files](backups.md#exporting-as-plain-files)).

### From eXist-db

Make a backup as you usually do (the dashboard's **Trigger Backup**, or
`bin/backup.sh`; unzip it if it is a zip). The backup is a folder tree
with your documents as files, which `urdr import` loads directly.

Import the folder of one project's collection (below,
`backup/db/edition`; the folder names follow your collections). `--all`
keeps the images, PDFs and other files beside your documents:

```sh
urdr import --all --ca urdr-data/tls/server.crt backup/db/edition edition letters
```

Each folder of an eXist-db backup also holds a `__contents__.xml` file
describing it for eXist-db's restore. `urdr import` recognises these and
leaves them out, so there is nothing to delete first.

That stores everything under `backup/db/edition` in the collection
`letters` of the database `edition`. The database must exist (create it
in the shell with `\create-database edition`); the collection is created
for you. Sub-folders become
sub-collections.

### From BaseX

`EXPORT path` in the BaseX console writes a database's resources to a
folder, and `urdr import` loads that folder in the same way:

```
> OPEN edition
> EXPORT /tmp/edition
```

```sh
urdr import --all --ca urdr-data/tls/server.crt /tmp/edition edition letters
```

### What `urdr import` takes

It stores `.xml` files and schemas and stylesheets (`.xsd`, `.rng`,
`.sch`, `.xsl`, `.xslt`) as XML, and XQuery files (`.xq`, `.xqy`,
`.xquery`, `.xql`, `.xqm`) byte for byte. Without `--all`, **everything
else is skipped**, images and PDFs included: the summary line says how
many (`skipped 1 file`), and a note suggests `--all`. With `--all`, those
files are stored too, exactly as they are, as binary resources; hidden
files and folders (names starting with `.`, such as `.git`) are still
left out. In Studio, **Upload folder** offers **Store the N skipped
files too** after an upload that skipped some (decision
`import-all-files`).
A file that is not well-formed is listed and the rest go on. Running the
import again replaces the documents, so you can fix a file and repeat.

## Reaching the server from programs

| eXist-db / BaseX | Urdr |
| --- | --- |
| REST API | the HTTP API, `/v1` ([Using Urdr over HTTP](http/connecting.md)); different addresses and JSON answers |
| XML-RPC, BaseX's client protocol and language bindings | Urdr's own protocol, through the [TypeScript](typescript/connecting.md) and [Rust](rust/connecting.md) clients or the shell |
| WebDAV | none; use `urdr import` or Studio's **Upload folder** |
| RESTXQ, apps served from the database | none; Urdr is a database, not an application server. Put your application in front of it |
| Java client (XQJ, XML:DB) | none; use the HTTP API from Java |

Both speak only TLS, and need a login; see [Getting started](getting-started.md).

## Errors

eXist-db often reports a Java exception name where Urdr gives a W3C
code, so code that checks error texts needs looking at. Urdr answers
standard errors with `err:` codes (`err:XPST0003` for a syntax error)
and its own with `urdr:` codes; see [Error codes](errors.md).

## Version and limits

- `xquery version "1.0"`, `"3.0"` and `"3.1"` run as XQuery 3.1.
  XQuery 4.0 is not supported: `xquery version "4.0"` answers
  `err:XQST0031`, so features that BaseX already offers from the 4.0
  drafts are not available.
- Time and memory limits per query differ from BaseX's defaults; the
  comparison is in [Running a server in
  production](production.md#how-urdr-compares-with-basex).
