# What works today

Urdr is pre-alpha: much works, some is still missing, and some features
exist in the server but are not yet reachable from every tool. This page
says which is which, so you do not have to find out by trial. It was
checked against `main` on 23 Nov 2026.

## Where each feature can be used

The columns are the shell (`urdr shell` and the other `urdr` commands),
the HTTP API (`/v1`), the TypeScript client (`clients/typescript`) and the
Rust client (`urdr-client`). "Rust API" means only programs that embed
Urdr as a Rust library can use it.

| Feature | Shell | HTTP | TypeScript | Rust client |
| --- | --- | --- | --- | --- |
| Run XQuery and XPath queries | yes | yes | yes | yes |
| Results as XML, JSON, text, HTML | yes | XML or JSON | yes | yes |
| External variables (safe user input) | `\bind` | yes | yes | yes |
| Choose XQuery or XPath, and a language version | `\language` | `"language"` (no version) | yes | yes |
| Serialization parameters for every query (such as `indent`) | `\serialize` | in the query (`declare option output:...`) | yes | yes |
| Show results as they arrive, and cancel a running query | yes (Ctrl+C cancels) | no | `stream`, `signal` | `query_stream` |
| Show a query's plan (`explain`) | `\explain` | no | yes | yes |
| Run an XSLT stylesheet ([guide](xslt.md)) | `\transform` | `/v1/transform` | yes | yes |
| Check a document against XML Schema ([guide](validation.md)) | `\validate` | `/v1/validate` | yes | yes |
| List what a document's schema allows ([guide](validation.md#what-a-schema-allows)) | `\describe-schema` | no | yes | yes |
| Create and drop databases and collections | yes | yes | yes | yes |
| Store, fetch and delete documents | yes | yes | yes | yes |
| Save or delete only if unchanged since read | yes | `If-Match` | yes | yes |
| Transactions over several steps ([guide](updates.md)) | `\begin`, `\commit`, `\rollback` | `Urdr-Transaction` | yes | yes |
| Store and fetch binary files (images, PDFs, query files) | `\store-binary`, `\get` | yes | yes | yes |
| List databases, collections and documents | `\ls` | yes | yes | yes |
| List a collection's indexes | `\indexes` | no | yes | yes |
| Show your own roles and grants | `\whoami` | no | yes | yes |
| Read the server's request log (administrators) | no | no | yes | yes |
| Read the server's metrics (administrators, [guide](monitoring.md)) | no | no (Prometheus page with `--metrics-listen`) | yes | yes |
| Upgrade databases to a new data format ([guide](upgrading.md)) | `urdr upgrade` | no | no | no |
| Import a folder tree | `urdr import`, `\import` | no | yes | yes |
| Export a database as plain files, read at one moment ([guide](backups.md#exporting-as-plain-files)) | `urdr export`, `\export` | no (lists in a transaction) | yes (Node.js) | yes |
| Users, roles and grants | yes | no | yes | yes |
| Compact a database | `urdr compact`, `\compact` | no | yes | yes |
| Check that the indexes match the documents ([guide](indexes.md#checking-the-indexes)) | `urdr check`, `\check` | no | yes | yes |
| Back up, list, restore and delete backups ([guide](backups.md)) | `\backup`, `\backups`, `\restore`, `\delete-backup` | no | yes | yes |
| Download a backup and upload it to another server ([guide](backups.md#copying-a-backup-to-another-machine)) | `urdr backup`, `urdr upload-backup`, `\download-backup`, `\upload-backup` | no | yes | yes |
| Check that backups are undamaged ([guide](backups.md#checking-that-backups-are-still-good)) | `urdr verify-backups`, on the server's machine | no | no | no |
| Back up on a schedule, into a folder you choose ([guide](backups.md#scheduled-backups)) | `[backups]` in `urdr.toml`, or `urdr serve --backup-every` | n/a (a server setting) | n/a | n/a |
| Declare a full-text index ([guide](full-text.md)) | `\create-fulltext-index` | no | yes | yes |
| Declare a range index ([guide](indexes.md#range-indexes-declared)) | `\create-range-index` | no | yes | yes |
| Turn a collection's value index off or on ([guide](indexes.md)) | `\value-index` | no | yes | yes |

To build an application on the TypeScript client, see
[Building an app in TypeScript](typescript/connecting.md); on the Rust
client, [Building an app in Rust](rust/connecting.md); from Python, R or
a shell script over HTTP, [Scripts over HTTP](http/connecting.md).

Missing entries are gaps in the tools, not in the server; they will be
filled as the tools catch up. The shell reference
([`docs/shell.md`](../shell.md)) and the HTTP reference
([`docs/http-api.md`](../http-api.md)) list exactly what each one has.

## The query language

- **XPath 3.1 and XQuery 3.1** are nearly complete: over 99% of the
  W3C test suite that applies passes (see
  [How Urdr is measured](measurements.md)). A query that declares
  `xquery version "1.0"` or `"3.0"` runs as 3.1 on the server; running
  it under the older versions' own rules is Rust API only
  (`urdr_xq_syntax::Version`). That
  includes FLWOR expressions, user-defined functions, library modules
  (stored in a database: [Library modules](modules.md)),
  maps and arrays, JSON functions (`parse-json`, `json-to-xml`,
  `xml-to-json`), regular expressions, dates and times, and collations.
  A construct that is not there yet answers `urdr:NIMP0001` with its
  line and column, never a wrong result.
- **Full-text search** works through Urdr's own functions, `ft:search`,
  `ft:score` and `ft:snippet` ([Full-text search](full-text.md)), with
  or without an index. The W3C Full Text syntax (`contains text`, with
  score variables and thesauri) works too, searching the text directly
  without an index
  ([XQuery Full Text](../query/xquery-full-text.md)).
- **XQuery Update** (`insert node`, `replace value of node`,
  `delete node`, `rename node`, `copy … modify`) changes stored
  documents from every tool, Studio included, either at once or as a
  step of a transaction that you commit or roll back. Two writers of
  the same document get a write conflict (`urdr:TXN0001`) rather than
  overwriting each other ([Changing documents](updates.md)).
- **XSLT 3.0** stylesheets run on the server from every tool, over a
  stored or sent document, and every `xsl:result-document` comes back
  with the result ([Running XSLT stylesheets](xslt.md)). Queries can
  call `fn:transform` too, over stored stylesheets and documents.
- **XML Schema validation** of stored documents and drafts works from
  every tool ([Checking documents against a schema](validation.md)).
- **RELAX NG and Schematron** checks run in queries on the server, with
  `validate:rng` and `validate:schematron`, from every tool
  ([Checking documents against a schema](validation.md#relax-ng-and-schematron-in-queries)).
  `\validate`, the HTTP API and Studio's check as you type use XML
  Schema only so far. DTD validation is still being built.
- **Schema-aware queries** (`import schema`, the `validate { }`
  expression, casts to a schema's types, `schema-element()`) work on the
  server from every tool, with XML Schemas stored in a database or
  downloaded from a listed schema site, named by their location
  ([XML Schema in queries](validation.md#xml-schema-in-queries)).
  Finding a schema by its namespace alone is not offered yet.
- **XInclude is not processed.** An `xi:include` element in a document
  you store, send or read stays an element as it is; Urdr does not
  replace it with the file it points to. If you need it, ask for it: it
  can be added later.

## Server and storage

These work from every tool, since they need no command:

- Documents survive restarts and crashes; each request is one
  transaction ([`docs/server.md`](../server.md)).
- TLS on every connection, logins with SCRAM, and the sandbox that keeps
  queries away from files, the network and programs unless you open them
  ([Users, security and limits](security.md)).
- The path index and value index are always on and need no setup
  ([Indexes](indexes.md)).
- Limits on query memory, result size, query time and document size,
  how long an unused transaction stays open, how many threads index
  builds use and how many requests the log keeps, all in `urdr.toml`
  ([Configuration reference](configuration.md)).

Each database records its data-format version, and a build that changes
the format refuses old databases until `urdr upgrade` has backed them up
and copied them into the new one ([Upgrading Urdr](upgrading.md)). Urdr
is still pre-alpha, so keep your source XML all the same.
