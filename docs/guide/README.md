# Urdr user guide

This guide is for people who run Urdr and store data in it: what you can
configure, what each setting does, and how we measure whether Urdr is fast,
small and correct enough. It is written in plain language; where a term
needs explaining, the page explains it the first time it appears.

The rest of `docs/` is for people building Urdr: work packages, storage
layouts, decision records and test harnesses. This guide links there when
you want the full detail, but you should not need to.

> **Status: pre-alpha.** Urdr is not ready for production. Settings and the
> file format can still change between builds. Each page says when a
> feature can only be set from Rust code (for programs that embed Urdr) and
> not yet from the server, shell or HTTP API.

## Pages

- [Getting started](getting-started.md): install, initialise, start, log in.
- [Your first database](first-database.md): a short guided session: store
  documents, query them, search the text, add a user, use HTTP.
- [Using Studio](studio.md): the web app: the query workbench, browsing
  data, right-click menus, and opening the guide's examples as queries.
- [What works today](what-works.md): which features you can use, and from
  which tool (shell, HTTP, TypeScript or Rust client).
- [Coming from eXist-db or BaseX](migrating.md): what changes in your
  queries (paths, modules, update syntax, full text), and moving your
  data over with `urdr import`.
- Tutorials
  - [Load a TEI corpus](tutorials/tei-corpus.md): import a small corpus
    of letters, get past the namespace trap, and ask first questions:
    who wrote to whom, when, and how many letters per year.
  - [Search the text](tutorials/full-text-search.md): `ft:search`,
    `ft:score` and `ft:snippet` on the letters, a full-text index, and
    notes for people coming from eXist-db.
  - [Check a corpus with RELAX NG and Schematron](tutorials/validation.md):
    two small schemas and one query that lists every problem.
  - [Turn the letters into web pages](tutorials/xslt.md): an XSLT
    stylesheet for one letter, a static site, and `fn:transform`.
  - [Correct the letters with XQuery Update](tutorials/updates.md):
    fix stored documents in place, try changes in a transaction, and
    see what happens when two people change the same letter.
  - [Keep an edition's files in a Studio project](tutorials/studio-projects.md):
    queries and stylesheets kept together, linked to the database, and
    shared as a zip or a folder.
- Querying
  - [Searching collections](collections.md): querying many documents at
    once with `collection()` and `doc()`, and which lookups stay fast.
  - [Indexes](indexes.md): which indexes exist, which are automatic, and
    what you can switch or declare.
  - [Full-text search](full-text.md): how text becomes searchable words,
    and the options per index: units, inline elements, skipped elements,
    TEI `choice`, languages, Latin spelling rules and stop words.
  - [Running XSLT stylesheets](xslt.md): turning stored XML into HTML,
    text or other XML with a stored or sent stylesheet, and getting back
    every file it writes.
  - [Library modules](modules.md): storing shared XQuery code in a
    database, importing it with `import module ... at`, and who may load
    whose code.
  - [Checking documents against a schema](validation.md): XML Schema
    validation of stored documents and drafts, from the shell, HTTP and
    the clients.
  - [Changing documents](updates.md): update queries that change stored
    documents in place, and transactions that save several steps
    together or not at all.
- Running a server
  - [Backups and restore](backups.md): packed copies of a database kept in
    the data directory, and new databases restored from them.
  - [Compaction and disk space](compaction.md): why the database file
    grows, how compaction shrinks it, and when it runs.
  - [Users, security and limits](security.md): logging in, users and
    roles, the sandbox, login rate limits and query limits.
  - [Running a server in production](production.md): recommended
    limits for small, medium and large machines, a certificate that
    browsers trust (Let's Encrypt or your university's IT), keeping
    stored data private, security fixes and how to report a flaw, and
    each release's list of components (SBOM).
  - [Monitoring a server](monitoring.md): the server's own log and its
    metrics, in Studio and for Prometheus.
  - [Upgrading Urdr](upgrading.md): data-format versions and
    `urdr upgrade`, which brings old databases up to date.
  - [Configuration reference](configuration.md): every server setting,
    flag, config-file key and environment variable, with defaults.
- Building an app in TypeScript
  - [Connecting from TypeScript](typescript/connecting.md): installing
    `@urdr/client`, certificates (self-signed ones too), logging in, and
    every connection setting.
  - [Running queries](typescript/queries.md): XQuery and XPath, user
    input as variables, time limits, streaming and cancelling.
  - [Results and output formats](typescript/results.md): XML, JSON,
    text and HTML results, how XML becomes JSON, and serialization
    parameters.
  - [Transforming with XSLT](typescript/xslt.md): running stylesheets
    on the server and getting back every file they write.
  - [Storing and fetching documents](typescript/documents.md):
    databases, collections, safe saving, transactions and imports.
  - [Errors and lost connections](typescript/errors.md): error codes,
    retrying conflicts, and reconnecting.
  - [Example: a catalog web service](typescript/example-app.md): a
    small Node.js web service that puts it all together.
  - [Client reference](typescript/reference.md): every method in one
    table.
- Building an app in Rust
  - [Connecting from Rust](rust/connecting.md): adding `urdr-client`,
    certificates, logging in, every connection setting, and one
    request at a time.
  - [Running queries](rust/queries.md): XQuery and XPath, results and
    output formats, user input as variables, time limits, streaming and
    cancelling.
  - [Transforming with XSLT](rust/xslt.md): running stylesheets on the
    server and getting back every file they write.
  - [Storing and fetching documents](rust/documents.md): databases,
    collections, safe saving, transactions, imports, indexes and
    backups.
  - [Errors and lost connections](rust/errors.md): `ClientError`, error
    codes, retrying conflicts, and reconnecting.
  - [Example: a catalog tool](rust/example-app.md): a small
    command-line program that puts it all together.
  - [Client reference](rust/reference.md): every method in one table.
- Scripts over HTTP: Python, R, curl
  - [Using Urdr over HTTP](http/connecting.md): certificates, logging
    in with a password or a token, and a small Python helper.
  - [Running queries](http/queries.md): XQuery and XPath, user input as
    variables, JSON, XML and raw answers, XSLT and validation.
  - [Storing and fetching documents](http/documents.md): databases,
    collections, safe saving with `ETag` and `If-Match`, and
    transactions.
  - [Errors](http/errors.md): status codes, error codes, and which are
    worth retrying.
  - [Example: a catalog tool in Python](http/example-app.md): a
    complete script that puts it all together.
- Reference
  - [Urdr's own functions](functions.md): `ft:` for full-text search,
    `validate:` for RELAX NG and Schematron, `urdr:` for deleting and
    renaming documents.
  - [Error codes](errors.md): what each `err:` and `urdr:` code means and
    what to do about it.
  - [How Urdr is measured](measurements.md): the disk size target, speed
    benchmarks and W3C conformance pass rates, and where to see them.

Read the pages in this order, or jump to the one you need. The guide is
plain Markdown, meant to be read on GitHub (decision `user-guide`). Urðr
Studio shows the same pages under Guides, in the order and the groups of
the list above.
