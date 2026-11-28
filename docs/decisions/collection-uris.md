# Collection and document names in queries

Taken on 20 Nov 2026, for work package P1-34.

`fn:collection`, `fn:uri-collection`, `fn:doc` and `fn:doc-available` name
stored data as the database, then the path in it, separated by `/`, as
BaseX does: `collection("dictdb/dict")`, `doc("dictdb/dict/a.xml")`. A
leading or trailing `/` is allowed. The database alone names all of its
collections. A collection includes its sub-collections, and only XML
documents; `collection()` with no argument is the context document's
collection. Documents come in path order. A stored document's
`document-uri` is `/database/path`, which `fn:doc` accepts back.
Collections, documents and databases the user may not read raise
`FODC0002`, as missing ones do, so names are not revealed.

Chosen over names relative to a default database from the request (two
forms, and a query whose meaning depends on a request setting) and over an
`urdr:` URI scheme (verbose, and unlike the queries people bring from eXist
or BaseX). Updates decision 32: a query is no longer limited to its
context document.

Since 28 Nov 2026 a `file:` URI given to `fn:collection` or
`fn:uri-collection` names a folder of files (decision
[`folder-collections`](folder-collections.md)). Names without a scheme
are as above.
