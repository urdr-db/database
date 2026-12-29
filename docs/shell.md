# The shell

`urdr shell` (crate `urdr-shell`, work package P1-25) connects to a server and runs XQuery queries and commands. It uses the Rust client `urdr-client` (decision 53), so it logs in with SCRAM-SHA-256-PLUS over TLS 1.3 like every other client.

```sh
export URDR_PASSWORD='a long passphrase'        # or leave unset to be asked
urdr shell --host localhost:7878 --ca urdr-data/tls/server.crt
```

| Option | Meaning |
| --- | --- |
| `--host`, `-H` | `host` or `host:port`; default `localhost:7878` |
| `--user`, `-u` | default `admin` |
| `--ca FILE` | PEM certificate to trust, such as a self-signed `tls/server.crt`; without it the system's roots are used |
| `--server-name NAME` | the name the certificate must carry, if not the host's |
| `--format auto\|xml\|json\|adaptive\|text\|html\|xhtml` | output method; by default (`auto`) each query's own `declare option output:method` applies, or `xml` |
| `--raw` | print results exactly as the server sends them |
| `-c STATEMENT` | run a statement and exit (repeatable) |
| `-f FILE` | run the statements in a file and exit |

The password comes from `URDR_PASSWORD`, or the shell asks for it without echoing. With `URDR_TOKEN` set to a login token (from `\token`, or the HTTP API's `POST /v1/tokens`), the shell logs in with the token instead and asks for no password (protocol 1.9, decision `login-tokens`).

## Typing statements

Anything you type is an XQuery query. It runs when a line ends with `;`, so a query can span lines (decision 54):

```
urdr> for $e in //entry
   ..> where $e/@num = '1'
   ..> return $e;
```

A `;` only ends a query outside brackets, string literals and comments, and not when it ends a prolog declaration, which XQuery itself ends with `;`. So this runs as one query:

```
urdr> declare variable $x external;
   ..> $x;
```

Results print item by item as the server sends them, so a large result starts showing at once and is never held whole. **Ctrl+C while a query runs cancels it** on the server (`Cancel`, spec/protocol §4) and prints `(cancelled after N items)`; the shell, its settings and an open transaction carry on, and a cancelled step of a transaction changes nothing. Ctrl+C at any other time ends the shell, as before (exit code 130); at the prompt it only clears the line.

Lines that start with `\` are commands, one per line, without `;`:

| Command | What it does |
| --- | --- |
| `\help` | list the commands |
| `\quit`, `\q` | leave (Ctrl-D works too) |
| `\context DB PATH` | run queries against a stored document, so `//lemma` searches it; `\context off` clears it |
| `\format auto\|xml\|json\|adaptive\|text\|html\|xhtml` | output method; `auto` leaves it to each query (decision `output-precedence`); without an argument, shows it |
| `\language xquery\|xpath [VERSION]` | run queries as XQuery (the default) or XPath, optionally of a version such as `3.1` (a version declaration in the query wins); without an argument, shows it |
| `\serialize NAME VALUE` | set a serialization parameter for every query, such as `\serialize indent no` or `\serialize omit-xml-declaration no`; it wins over the query's own `declare option output:…`. `\serialize NAME off` drops it, `\serialize NAME` shows it, and `\serialize` lists them all. With indenting set this way, use `\raw on` so the shell does not indent again |
| `\raw on\|off` | indenting on or off |
| `\explain QUERY` | show the plan QUERY would run with, one operator per line, without running it; uses the current `\context`, so it shows the indexes the query would use there (decision 58) |
| `\timing on\|off` | show how long each query took |
| `\assertions on\|off` | check `xsl:assert` instructions when `\transform` runs a stylesheet; off by default, as the XSLT specification asks |
| `\timeout MS` | stop queries after MS milliseconds (0: no limit) |
| `\cores [N]` | run the queries and stylesheets that follow on at most N threads (0: the server's number, which N cannot go above); without N, show the setting. The result is the same for every number |
| `\bind NAME VALUE`, `\bind NAME as TYPE VALUE` | give the external variable NAME a value, sent with every query and `\explain` until `\unbind` (see [Passing input to a query](#passing-input-to-a-query)); without arguments, list the bound variables |
| `\unbind [NAME]` | forget NAME's value, or every value |
| `\ls [DB [PATH]]` | list the databases you may read; with DB, its top-level collections; with PATH, that collection's sub-collections (ending in `/`) and its documents with their sizes and versions. Only what you may read is shown (decision `listing-requests`). While a transaction on DB is open, it lists what the transaction sees (protocol 1.18) |
| `\create-database NAME`, `\drop-database NAME` | databases |
| `\create-collection DB PATH`, `\drop-collection DB PATH` | collections |
| `\store DB PATH FILE [VERSION] [--create\|--replace]` | store a file as a document, replacing one that exists; with VERSION, as `\ls` shows it, only if the document is still at that version (decision `conditional-store`). `--create` stores only if nothing is at PATH yet (`urdr:RES0002` otherwise), `--replace` only if something is (`urdr:RES0001` otherwise) |
| `\store-binary DB PATH FILE [VERSION] [--create\|--replace]` | store a file byte for byte as a binary resource, such as an image or an XQuery file, replacing what is there; with VERSION, only if it is still at that version; `--create` and `--replace` as for `\store`. Needs protocol 1.6 (decision `binary-store`) |
| `\get DB PATH [FILE]` | print a document or binary resource, or save it to FILE |
| `\delete DB PATH [VERSION]` | delete a document; with VERSION, only if it is still at that version |
| `\begin DB`, `\commit`, `\rollback` | open a transaction on DB, then save or throw away everything it did. While it is open, queries (update queries too), `\store`, `\store-binary`, `\get`, `\delete` and `\ls` on DB run in it and see each other's changes, and the prompt shows `[txn DB]`. A write conflict (`urdr:TXN0001`) ends it. Ending the shell rolls an open transaction back (protocol 1.2, spec/protocol §4e) |
| `\import SOURCE DB COLLECTION [--all]` | import a file or a folder tree; `--all` keeps every file; an export's folder as it was exported; COLLECTION `/` is the database's top level (see below) |
| `\export DB FOLDER [COLLECTION]` | write the database, or one collection, into a new or empty folder as plain files, read at one moment (see below) |
| `\http-schemas [on \| off]` | let the server download schemas on plain `http:` from listed sites when checking documents and describing schemas; turning it on prints what that risks: such a download can be read and changed on the way, and the server's copy is then used by everyone. Off by default; `--allow-http-schemas` turns it on from the start. Until it is on, `\validate` lists the plain `http:` schemas it did not download (decision `schema-sources`) |
| `\validate DB PATH [SCHEMA]` | check a stored document against its schemas, in XML Schema, RELAX NG, Schematron and DTD: the SCHEMA given (`/db/path` or relative to PATH), or every one its location hints (`xml-model`, `xsi:`, DOCTYPE) name. Prints `valid` or `invalid` with one line per issue (path, message, constraint; `warning:` or `info:` for Schematron advice, which does not make the document invalid), or `not checked` with the reason; then `checked:` with the languages, `note:` with what was left out, and the schemas read (decision `validate-request`, guide page [Checking documents against a schema](guide/validation.md)) |
| `\validate-file FILE DB PATH [SCHEMA]` | the same for a local file, checked as if stored at PATH; nothing is stored |
| `\describe-schema DB PATH [SCHEMA]` | list what a stored document's schema allows (XML Schema, or RELAX NG in XML syntax): one block per element, `Q{ns}local` with `(root)` where it may be the document element, then its children, its attributes (`(required)`, `= a \| b` for listed values; `*` where a wildcard allows more) and its text. The schema is found as for `\validate` (decision `describe-schema`) |
| `\describe-schema-file FILE DB PATH [SCHEMA]` | the same for a local file, read as if stored at PATH; nothing is stored |
| `\transform DB STYLESHEET [SOURCE] [NAME=VALUE ...] [--OPTION ...]` | run the XSLT stylesheet stored at STYLESHEET over the document SOURCE of the same database and print the result; `NAME=VALUE` words set stylesheet parameters as strings. Options: `--source DB PATH` takes the source from another database, `--source-file FILE` sends a local file as the source, `--stylesheet-file FILE` sends a local file as the stylesheet, read as if stored at STYLESHEET so its imports resolve there, `--template NAME` and `--mode NAME` set the initial named template and mode, and `--bound` also sends the values of `\bind` as parameters, with their types (a `NAME=VALUE` word wins over a bound value of the same name). Result documents of `xsl:result-document` are listed, not printed. Messages of `xsl:message` print first, one `message:` line each, also when the run fails; so do the warnings a mode asks for, as `message: warning: ...`. Uses `\timeout` and `\assertions` (decision `transform-request`, guide page [Running XSLT stylesheets](guide/xslt.md)) |
| `\transform-save FOLDER DB STYLESHEET [SOURCE] [NAME=VALUE ...] [--OPTION ...]` | like `\transform`, and save each result document in FOLDER under its `href`, creating sub-folders; an `href` outside the folder (absolute, `..`, another scheme) is refused |
| `\compact DB` | compact a database (see below) |
| `\check DB` | compare every index of a database with its documents (see below) |
| `\indexes DB [COLLECTION]` | list each collection you may read, or COLLECTION, with its value index (on, off, or deferred until `\reindex`), its full-text indexes as they were declared (unit paths, then what differs from the defaults) and its range indexes (`range dates: //entry by date:@date`) (decisions `list-indexes`, `index-admin`) |
| `\create-range-index DB COLLECTION NAME TARGET TYPE:EXPR ...` | declare a range index on the nodes of TARGET (`//entry`), keyed by each field in order; see [Indexes from the shell](#indexes-from-the-shell). Needs `manage` on the collection |
| `\drop-range-index DB COLLECTION NAME` | drop a range index; needs `manage` on the collection |
| `\create-fulltext-index DB COLLECTION NAME UNIT ... [OPTIONS]` | declare a full-text index whose search results are the UNIT paths (`//entry`); see [Indexes from the shell](#indexes-from-the-shell). Needs `manage` on the collection |
| `\drop-fulltext-index DB COLLECTION NAME` | drop a full-text index; needs `manage` on the collection |
| `\value-index DB COLLECTION on\|off` | turn a collection's value index on or off; needs `manage` on the collection (decision `index-admin`) |
| `\reindex DB COLLECTION` | build the value indexes an import cut short left off; needs `manage` on the database (see below) |
| `\backup DB` | back up a database into the server's backups folder; prints the backup's id, records and size. Needs `manage` on the database (decision `database-backup`, guide page [Backups and restore](guide/backups.md)) |
| `\backups [DB]` | list the backups you may see, of DB or of every database: database, id, when it was taken (UTC), records and size |
| `\restore DB ID NAME` | create database NAME from backup ID of DB; NAME must not exist, so a restore never replaces a database. Administrators only |
| `\delete-backup DB ID` | delete a backup. Administrators only |
| `\download-backup DB ID FOLDER` | copy backup ID of DB from the server into a new or empty local FOLDER ([guide](guide/backups.md#copying-a-backup-to-another-machine)). Administrators only |
| `\upload-backup FOLDER DB` | copy a downloaded backup from local FOLDER to the server, as a backup of DB to restore. Administrators only |
| `\log [N \| all \| after ID]` | show the server log: the newest N entries (20 without N), every entry the server keeps, or those after entry ID, oldest first. One line per entry (id, time in UTC, user and address, request, what it named, how it ended, how long it took, the error), then a query's text, indented. An HTTP API request shows as the request that does the same, followed by `(http METHOD PATH STATUS)` (protocol 1.13). Reading the log is not itself logged. Administrators only (decision `server-log`) |
| `\metrics` | show what the server has counted since it started: connections, requests by kind and outcome with their average time, HTTP API answers by status, database sizes. Administrators only; needs protocol 1.3 (decision `server-metrics`, guide page [Monitoring](guide/monitoring.md)) |
| `\max-query-cores [N\|default]` | show the most threads one query or transformation may use on this server and where the number comes from (the server's configuration, an administrator, or the default); with N, 1 to 64, set it for every request that starts afterwards; with `default`, forget the number set. The server keeps it over a restart. A number of the server's configuration holds over it, and setting one is then refused. Administrators only; needs protocol 1.17 (decision `kept-limits`, guide page [Changing the threads of a query](guide/security.md#changing-the-threads-of-a-query-while-the-server-runs)). `\cores N` asks for fewer in this session |
| `\sandbox` | list what queries may reach: the folders (`read only` or `read and write`) and hosts from the server's configuration, those administrators opened, and, for administrators, the folder roots. Users see the folders with the `files` grant and the hosts with `network`; needs protocol 1.15 (work package P1-21, guide page [Sandbox](guide/security.md#opening-folders-and-hosts-while-the-server-runs)) |
| `\open-folder DIR [write]`, `\close-folder DIR` | open a folder to queries, read only or with `write` for writing too, or close one administrators opened. DIR must exist and lie under a folder root (`--allow-folder-root`); the server keeps it. Administrators only |
| `\open-host PATTERN`, `\close-host PATTERN` | open a host to queries (`example.org`, `*.example.org`, optionally `:PORT`, or `http://name[:PORT]` for plain `http:`), or close one administrators opened. Administrators only |
| `\schemas` | list the sites schemas may be downloaded from (those of the server's configuration, then those administrators added) and the copies the server keeps, with their size, when they were fetched and `(plain http)` where it applies. Any user may list them; needs protocol 1.4 (decision `schema-sources`) |
| `\add-schema-site SITE`, `\remove-schema-site SITE` | add or remove a site schemas may be downloaded from: `tei-c.org`, `*.example.org` (sub-domains only), optionally with `:PORT`; sites of the server's configuration cannot be removed. Administrators only |
| `\refresh-schemas [URL ...]` | download the copies at URL again, or every copy; a failed download keeps the old copy (`urdr:SCHM0001`). Administrators only |
| `\forget-schemas URL ...` | remove the copies at URL; the next check downloads them again. Administrators only |
| `\users`, `\roles` | list users and roles with their grants |
| `\whoami` | show your user, roles and every grant that applies to you; any user may run it |
| `\token` | make a login token for your user, valid for an hour: set `URDR_TOKEN` to it to log in without the password. It is also an HTTP API bearer token. Keep it secret |
| `\revoke-token TOKEN` | end a login token; succeeds also when it had already ended |
| `\create-user NAME`, `\password [NAME]` | asks for the password twice; only a SCRAM credential is sent (decision 50) |
| `\drop-user NAME`, `\create-role NAME`, `\drop-role NAME` | users and roles |
| `\add-role USER ROLE`, `\remove-role USER ROLE` | give and take roles |
| `\grant PRIVILEGE [DB[/COLLECTION]] to role\|user NAME` | for example `\grant read dict to role readers`, `\grant write dict/haller to user ada`, `\grant create-database to user ada`; `files`, `network` and `processes` let queries reach what the server opens (see `docs/server.md`) |
| `\revoke PRIVILEGE [DB[/COLLECTION]] from role\|user NAME` | take a grant away |

History is kept in `~/.urdr_history` (or `URDR_HISTFILE`). Tab completes commands and XQuery keywords.

## Output

Each result item is printed on its own. Elements and documents are indented when their content is only elements; an element that mixes text and markup, as TEI prose does, is printed exactly as it came, so no spaces are added to or removed from text. JSON output is indented too. `--raw` or `\raw on` turns this off.

## Scripts

With `-c`, `-f` or input that is not a terminal, the shell runs the statements once, in order, and exits:

```sh
urdr shell --ca server.crt -c '\context dict haller/1.xml' -c "//lemma[. = 'všemír']/ancestor::entry/@num" --format json
urdr shell --ca server.crt -f load.urdr
urdr shell --ca server.crt < load.urdr
```

A query given with `-c` needs no `;`. The first failing statement stops the script; its error, with code and, for query errors, line and column, goes to standard error. Exit codes: 0 when everything ran, 1 when a statement failed, 2 when the shell could not connect or log in. For `\create-user` and `\password` in scripts, set the new password in `URDR_NEW_PASSWORD`.

## Passing input to a query

Input such as a search word belongs in an external variable, never pasted into the query text: a quote in the input could then change what the query does. The query declares the variable, and `\bind` gives it a value:

```
urdr> \bind word všemír
urdr> declare variable $word external;
   ..> //lemma[. = $word];
```

The value is the rest of the line, spaces included, and a string (`xs:string`). `\bind NAME as TYPE VALUE` sends another type: an atomic type such as `xs:integer`, `xs:double`, `xs:boolean` or `xs:date`, `xml` for an XML document, or `json` for a JSON text, read as `parse-json` would:

```sh
urdr shell --ca server.crt --format text \
  -c '\bind limit as xs:integer 10' \
  -c "\bind word $WORD" \
  -c 'declare variable $word external; declare variable $limit as xs:integer external;
      (//lemma[. = $word])[position() le $limit]'
```

NAME is written with or without `$`, as `word` or `Q{uri}word` for a name in a namespace. Binding a name again replaces its value. Values stay bound for the rest of the session and are sent with every query; a query that does not declare a variable ignores it. A variable the query declares as `external` without a default and that is not bound fails with `err:XPDY0002`, and a value of the wrong type for the declared one with `err:XPTY0004`. `\bind` without arguments lists the values; `\unbind NAME` forgets one, `\unbind` all.

## Importing files

`urdr import` loads a file, or a whole folder tree, into a running server (decision 65). It takes the same connection options as the shell:

```sh
URDR_PASSWORD=... urdr import --ca server.crt ./dictionary dict haller
```

A folder's files are stored in the collection, and each sub-folder becomes a sub-collection of the same name, recursively. XML documents, schemas (`.xsd`, `.rng`, `.sch`) and stylesheets (`.xsl`, `.xslt`) are stored as XML, and XQuery and XPath files (`.xq`, `.xqy`, `.xquery`, `.xql`, `.xqm`, `.xpath`, `.xp`) byte for byte as binary resources, which needs a server on protocol 1.6; extensions are matched in any case (decision `folder-import`). Studio's **Upload folder** and the TypeScript client's `importFiles` take the same files. The collection and sub-collections are created when missing; the collection's parent must exist. Documents that exist are replaced, so importing the same folder again brings the database up to date with it. Other files are skipped, and symbolic links are never followed. `--all` stores every other file too, byte for byte as a binary resource: images, PDFs, CSS and the like, such as the facsimiles of a digital edition (decision `import-all-files`). Hidden files and folders (names starting with `.`, such as `.git` and `.DS_Store`) and the `Thumbs.db` and `desktop.ini` files Windows leaves behind are skipped even then. A file named as the source is stored with `--all` as binary unless it is an XML file. Without `--all`, when files were skipped that it would have stored, a note on standard error says so. The `__contents__.xml` file eXist-db writes into every folder of a backup (one that names eXist-db's namespace near its start) is always skipped, so an eXist-db backup imports as it is. A file the server refuses, for example one that is not well-formed, is reported and the import goes on. The last line says what was done (`stored 17 documents, created 3 collections, skipped 1 file, 0 failed`); failures are listed on standard error. Exit codes: 0 when everything was imported, 1 when some files failed, 2 when the import could not run. Everything goes through the server with the user's own permissions. `\import` in the shell does the same, and embedding programs call `Session::import`.

An import that stored 16 MB of XML or more then compacts the database, if the user has `manage` on it, and prints a second line such as `compacted dict: 1204331 records, 137.4 MB -> 61.2 MB in 4.3 s` (decision `compaction-schedule`). `--compact` compacts after any import (an error without `manage`), and `--no-compact` never does.

An import of 16 MB of XML or more also turns off the value, full-text and range indexes of each collection it fills while it stores the documents, and builds them in one step at the end (decision `bulk-import`). That stores the documents several times faster. Each document can be queried as soon as it is stored; until the indexes are built, lookups and full-text searches in those collections give the same answers, only more slowly. The report line then ends with `, value index built at the end`. `--no-bulk` keeps the index on throughout, as for a small import. Turning the index off needs `write` on the collection, as the import itself does. Building it at the end pauses every write to the database, so that needs `manage` on the database, as compacting does; without it the report line ends with `, value index built by the server once the database is idle` instead, and the server builds it after five minutes without requests to that database.

If an import stops halfway, for example because the connection dropped, the index stays off until the server builds it: after five minutes without requests to that database, or when the database next opens. `\reindex DB COLLECTION` in the shell, or `Session::build_value_indexes`, builds it at once; both need `manage` on the database.


COLLECTION `/` imports into the database's top level: the folder's sub-folders become top-level collections, and files directly in the folder fail, since a database holds documents only inside collections. That is how a whole database's export comes back (below).

## Exporting a database

`urdr export` writes a database, or one collection, into a folder as plain files (decision `xml-export`). It takes the same connection options as the shell:

```sh
URDR_PASSWORD=... urdr export --ca server.crt dict ./dict-export           # the whole database
URDR_PASSWORD=... urdr export --ca server.crt dict ./haller-export haller  # one collection
```

Each collection becomes a folder, each XML document a file with its bytes exactly as stored (entity references, CDATA sections, comments and the document type declaration included), and each binary resource a file with its bytes. The folder must be new or empty, so an export never mixes with other files or overwrites any. Everything is read in one transaction, so the export shows the database as it was when it began, whatever is stored meanwhile; until it ends, the database cannot be compacted. A server older than protocol 1.18 cannot list in a transaction: the export then says that documents stored meanwhile may be missing. Only what you may read is exported. Users, roles and grants are not part of an export. Each collection's full-text and range indexes are, and a value index turned off: the manifest lists them as `\indexes` shows them, and the output says how many (`with 3 full-text and range indexes, which an import declares again`).

Names that files cannot hold are written another way, and the output lists each one (`letters/con.xml written as letters/%63on.xml`): `%`, control characters and `\ : * ? " < > |` become `%XX`, as do a leading `.`, a trailing `.` or space, and the first letter of a name Windows reserves (`con`, `nul.xml`). Last, the export writes `urdr-export.json`, which lists every collection and resource with its stored name, its file and whether it is XML or binary. A folder with that file holds a finished export; a failed export leaves none. Two names that a file system takes as one, such as `A.xml` and `a.xml` on Windows and macOS, stop the export with an error naming both; export to a disk that tells them apart, or rename one.

The last line says what was done (`exported 1204 documents, 3 binary resources and 12 collections (41.3 MB) to ./dict-export`). Exit codes: 0 when everything was exported, 2 when the export failed. `\export DB FOLDER [COLLECTION]` in the shell does the same.

To bring an export back, import its folder: `urdr import ./dict-export dict /` for a whole database (into a new, empty database), or `urdr import ./haller-export dict haller` for a collection. The import reads `urdr-export.json` and stores every collection and resource under its stored name and as the kind it was, whatever its file is called, and only what the file lists. Then it declares the indexes again, each built once for the stored documents (`declared 3 indexes` in its last line); that needs `manage` on the collections, and an index it cannot declare is listed with the files that failed. An index the collection has already is kept if it is declared the same. If it has one of the same name declared otherwise, the import stops before storing anything and names it: drop that index, import somewhere else, or add `--no-indexes`, which leaves the export's index settings out (`\import FOLDER DB COLLECTION --no-indexes` in the shell).

## Indexes from the shell

A key field of `\create-range-index` is written `TYPE:EXPR`: the type, a colon, then an XQuery expression from the target node, without spaces. The types are `string`, `integer`, `decimal`, `double`, `date`, `datetime` and `boolean`; `string[COLLATION]:EXPR` orders text by a collation. Several fields make a composite key, compared field by field:

```text
urdr> \create-range-index dict haller dates //entry date:@date
urdr> \create-range-index dict haller headwords //entry string[http://www.w3.org/2013/collation/UCA?lang=cs]:form/orth integer:@n
```

An expression with spaces in it, such as `substring-before(form, ' ')`, needs a client or Studio.

`\create-fulltext-index` takes the unit paths, then any of `skip=E,...` (elements whose text is left out), `inline=E,...` (elements whose text joins the words around it, added to the TEI defaults), `inline-only=E,...` (the same, replacing the defaults), `language=cs|la|en`, `no-latin-rules` and `lemmas` (also file each word under its lemmas, so that `ft:search` with option `lemma` uses the index):

```text
urdr> \create-fulltext-index dict haller entries //entry //sense/example skip=note language=cs lemmas
```

`\value-index DB COLLECTION off` makes lookups in the collection use the path index at once; the index's entries are dropped at the next value index build. `on` builds the index at once when you also have `manage` on the database, since writes to the whole database wait meanwhile; otherwise the server builds it once the database has been idle for five minutes, and `\indexes` shows it as deferred until then (decision `index-admin`). See [Indexes](guide/indexes.md) for what each kind of index does.

## Compacting a database

A database file grows as data is loaded and changed, and it does not shrink by itself: space freed by deletes and old versions is reused, but the file keeps its length, and pages filled in random order stay partly empty. `urdr compact` copies a database, packed, into fresh files that replace the old ones (decision 77), like `VACUUM` in SQLite or PostgreSQL. Before the copy it packs full-text postings into records shared by many documents (decision `fulltext-shared-records`):

```sh
URDR_PASSWORD=... urdr compact --ca server.crt dict
```

It prints one line with the records copied and the data file's size before and after, and exits with 0, or with 2 and the error on standard error. It needs `manage` on the database, and free disk space for the copy while it is made. Queries and changes go on meanwhile (decision `online-compaction`; see the [guide](guide/compaction.md) for when it is refused). `\compact DB` in the shell does the same, and embedding programs call `Session::compact_database`.

## Checking a database's indexes

An index is a lookup table beside the documents. Were it to say something the documents do not, queries would give wrong answers without an error. `urdr check` reads every document, works out the entries it should have in each index, and compares them with those stored (decision `index-check`):

```sh
URDR_PASSWORD=... urdr check --ca server.crt dict
# checked dict: 5 documents, 17868805 index entries in 4.9 s: no problems
```

It changes nothing, and queries and changes go on meanwhile. Each mismatch gets a line that names the index and the document, and the exit code is then 1; it is 0 when everything matches, and 2 with the error on standard error when the check could not run. Indexes that wait to be built after an import are listed, not checked. It needs `manage` on the database. `\check DB` in the shell does the same, and embedding programs call `Session::check_indexes`. What to do about a mismatch: [the guide](guide/indexes.md#checking-the-indexes).

## Copying a backup to another machine

`urdr backup DATABASE FOLDER` backs a database up on the server and downloads that backup into a new or empty local folder; with `--id ID` it downloads a backup the server already has. `urdr upload-backup FOLDER DATABASE` sends such a folder to a server, which keeps it as a backup of DATABASE, to restore with `\restore` (decision `backup-transfer`). Both are for administrators, print one line for each step, and exit with 0, or with 2 and the error on standard error:

```sh
URDR_PASSWORD=... urdr backup --ca server.crt dict ./dict-2026-11-28
URDR_PASSWORD=... urdr upload-backup --host other:7878 --ca other.crt ./dict-2026-11-28 dict
```

In the shell, `\download-backup DB ID FOLDER` and `\upload-backup FOLDER DB` do the same for a backup that exists. See [Backups and restore](guide/backups.md#copying-a-backup-to-another-machine).

`crates/urdr-server/tests/shell.rs` runs the slice 1 scenario this way against a live server, including a restart.

`EXPLAIN` comes with a small protocol addition, reviewed on its own.
