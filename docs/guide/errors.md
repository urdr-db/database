# Error codes

When Urdr cannot do what you asked, it answers with an **error code** and
a message, such as

```text
urdr:PERM0001: user ada may not create databases
```

The code is like a reference number on a form letter: the message
explains this particular case, and the code says which kind of problem it
is, so scripts can react to it and you can look it up here. Every tool
shows the same codes: the shell prints them, the HTTP API returns them as
`{"code": …, "message": …}` with a matching HTTP status, and the clients
raise them as errors.

Codes come in two families:

- **`err:` codes** are the W3C's own, the same in every XQuery and XPath
  processor. They mean the query itself has a problem. For query errors
  the shell adds the line and column, such as
  `err:XPST0003 (line 1, column 8)`.
- **`urdr:` codes** are Urdr's, for everything around the query: logging
  in, permissions, storage, transactions, limits.

## Query errors (`err:`)

There are hundreds of W3C codes; these are the ones you will meet most.
The letters tell you when the problem was found: `XPST` and `XQST` while
reading the query (**static**, before anything ran), `XPDY` and `XQDY`
while running it (**dynamic**), `XPTY` and `XQTY` for a value of the
wrong type, and `FO…` inside a function.

| Code | What it means | What to do |
| --- | --- | --- |
| `err:XPST0003` | The query is not valid XQuery: a typo, a missing bracket or quote. | Look at the line and column given. |
| `err:XPST0008` | A variable or name is used that was never declared. | Check the spelling, or declare it (`declare variable $x external;`). |
| `err:XPST0017` | No function of that name takes that many arguments. | Check the name, the prefix and the number of arguments. Coming from eXist-db? Urdr has no `ft:query`: write `ft:search(//lemma, $q)` instead of `//lemma[ft:query(., $q)]` (see [Full-text search](full-text.md)). |
| `err:XPDY0002` | A path such as `//book` has nothing to start from. | Pick a document with `\context`, the HTTP `context` field, or start from `doc(...)` or `collection(...)`. |
| `err:XPTY0004` | A value has the wrong type, such as a sequence of several items where one is needed. | Narrow the value, for example with `[1]`, or convert it. |
| `err:FORG0001` | A value cannot be converted, such as `xs:integer('twelve')`. | Check the data, or guard with `castable as`. |
| `err:FOER0000` | The query called `fn:error()` itself. | Read the message the query gave. |
| `err:XQST0059` | `import schema` or `import module` found nothing to load: no `at` location, nothing stored there, no `read` permission on it, another target namespace, a refused download; for a module also a location outside the server, an XML document instead of text, or a writer of its collection without all of your privileges. | Name it with `at "/database/collection/file"`; the message says which case it is (see [XML Schema in queries](validation.md#xml-schema-in-queries) and [Library modules](modules.md)). |

For the mistakes people make most while writing a query or stylesheet,
the message also says how to fix it, the same in every tool:

```text
err:XPST0017: count() takes 1 argument, not 2
err:XPST0017: there is no function substring-befor(). Did you mean substring-before()?
err:XPST0008: the variable $titel is not declared. Did you mean $title?
err:XPST0081: namespace prefix 'tei' is not declared. Declare it at the top of the query: declare namespace tei = "http://www.tei-c.org/ns/1.0";
err:XPST0003: expected ':=', found '='. Use := to give a variable its value in let and declare variable; a single = compares two values
err:XPST0003: expected ')', found end of query. The '(' at line 3, column 9 is never closed: add ) where it should end
```

"Did you mean" picks the known name a letter or two away from the one
written; when nothing is that close, the message says how to declare or
bind the name instead. In a stylesheet the advice names XSLT's own
declarations, such as `xsl:variable` and `xmlns:` on `xsl:stylesheet`.

The W3C lists every code in the
[XQuery 3.1 specification](https://www.w3.org/TR/xquery-31/#id-errors)
and the [functions specification](https://www.w3.org/TR/xpath-functions-31/#error-summary).

## Urdr's errors (`urdr:`)

**Logging in and permissions**

| Code | What it means | What to do |
| --- | --- | --- |
| `urdr:AUTH0001` | The login failed: unknown user or wrong password. Urdr does not say which, so nobody can find out which user names exist. A login is refused with the same code when something between client and server took over the encrypted connection or changed the login. | Check both. If they are right, check whether a proxy opens the encryption on the way ([Logging in](security.md#logging-in)). Over HTTP this is `401`. |
| `urdr:PERM0001` | You are logged in, but your roles do not allow this, or the sandbox keeps the query away from a file, host or program. | Ask an administrator for the grant ([Users, security and limits](security.md)). |

**Databases, collections and documents**

| Code | What it means | What to do |
| --- | --- | --- |
| `urdr:RES0001` | Not found: the database, collection, document, user, role, backup or index does not exist. | Check the name; `\ls` lists what is there. |
| `urdr:RES0002` | Already exists. | Pick another name, or drop the old one first. |
| `urdr:RES0003` | A name is not allowed, for example a document path that names no collection, or a change to the built-in `admin`. | See the message for the rule. |
| `urdr:RES0004` | Someone changed the document since you read it, so your save was refused and nothing changed. | Read it again, reapply your change and save. |
| `urdr:DOC0001` | The text is not well-formed XML, or an update query would leave a stored document without exactly one root element. | The message gives the byte where the parser stopped, or the document. To remove a document, use `urdr:delete-document`. |

**Changing data and transactions** ([Changing documents](updates.md))

| Code | What it means | What to do |
| --- | --- | --- |
| `urdr:TXN0001` | Write conflict: another transaction changed the same document first. Nothing of yours was saved. | Safe to run again. |
| `urdr:TXN0002` | One update or transaction tried to change more than one database. | Split it into one per database. |
| `urdr:TXN0003` | The transaction is no longer open: it was committed, rolled back, or rolled back after 5 minutes without a step. | Begin a new one. |
| `urdr:UPD0001` | An update query names the same document in two of `fn:put`, `urdr:delete-document` and `urdr:rename-document`. | Do one thing to each document per query. |

**Indexes, search and schemas**

| Code | What it means | What to do |
| --- | --- | --- |
| `urdr:INDX0001` | An index definition is wrong, or a document was refused because an index could not read a key from it. | See the message ([Indexes](indexes.md)). |
| `urdr:FTQY0001` | The search text given to `ft:search` or `ft:snippet` is not valid, such as an unclosed `"`. | See [Full-text search](full-text.md). |
| `urdr:SCHM0001` | A schema could not be loaded or downloaded. | Check the schema; for web schemas, see [Schemas on the web](validation.md#schemas-on-the-web). |
| `urdr:VALS0001` | A RELAX NG or Schematron schema given to `validate:*` is not correct. | The message gives the reason and place. |
| `urdr:VALS0002` | A Schematron schema cannot run: an unknown phase, or an error in a rule's XPath. | Fix the schema or the phase name. |

**Limits and stopping**

| Code | What it means | What to do |
| --- | --- | --- |
| `urdr:TIME0001` | The query ran past its time limit. | Raise the limit (`\timeout`, `timeout_ms`), or make the query cheaper; `\explain` shows its plan. |
| `urdr:CANC0001` | The query was cancelled, for example with Ctrl-C. | Nothing; it was on purpose. |
| `urdr:LIMT0001` | The query held more memory than the server allows. | Return less at once, or ask the administrator ([Configuration](configuration.md)). |
| `urdr:LIMT0005` | The server is busy: the queries running at the same time already hold all the memory the server lets queries hold together (`query_memory_total`). Nothing was changed, and the query itself may well fit. | Send it again a little later. If it happens often, ask the administrator ([Configuration](configuration.md)). |
| `urdr:LIMT0002` | The results were larger than the server sends; results already sent stand. Or function calls were nested too deeply, as when a function calls itself without end; the message says which. | Return less, or page through results. For nested calls: check that the recursion ends, or use `fold-left` or a `for` expression over a long list. |

**Server, storage and protocol**

| Code | What it means | What to do |
| --- | --- | --- |
| `urdr:NIMP0001` | The query uses something this build does not have yet. Urdr never quietly gives a wrong answer instead. | See [What works today](what-works.md). |
| `urdr:STOR0001` | A disk error or damaged database files. The request had no effect. | Check the disk and the server's log; restore from a backup if needed ([When a database cannot be opened](production.md#when-a-database-cannot-be-opened)). If the message says that the disk is almost full, delete something and compact, or free space, and send the request again ([When the disk gets full](compaction.md#when-the-disk-gets-full)). |
| `urdr:STOR0002` | The database was written in another data format than this build reads. | Run `urdr upgrade` ([Upgrading Urdr](upgrading.md)). |
| `urdr:PROT0001` to `PROT0005` | The client and server do not understand each other: no shared protocol version, a broken or oversized message. | Update the client; these mean a client bug, not a mistake of yours. |
| `urdr:HTTP0001` to `HTTP0010` | Problems particular to the HTTP API, such as a wrong content type or too many logins at once. | Listed with their HTTP status in [`docs/http-api.md`](../http-api.md#errors). |

The full table, with which errors end the connection, is in
[`spec/protocol/README.md`](../../spec/protocol/README.md).
