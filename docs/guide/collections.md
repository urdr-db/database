# Searching collections

A query can search one stored document, its *context document*, or many
documents at once. This page is about the second: `collection()` and
`doc()`.

Think of a database as a bookcase, a collection as a shelf (with smaller
shelves inside it) and a document as one book. A context document is one
book open on the desk. `collection()` hands the query a whole shelf.

## Naming documents and collections

Names start with the database, then the path in it, separated by `/`
(decision `collection-uris`, the same form as BaseX):

| You write | You get |
|-----------|---------|
| `collection("library/glossary")` | every document in collection `glossary` of database `library`, **and in its sub-collections** |
| `collection("library")` | every document in the database |
| `collection()` | the context document's collection (an error without a context document) |
| `doc("library/glossary/a.xml")` | one document |
| `uri-collection("library/glossary")` | the names of the documents, without reading them |
| `doc-available("library/glossary/a.xml")` | whether `doc()` would find it |

A leading or trailing `/` is allowed: `"/library/glossary/"` is the same
collection. Documents come in path order: `glossary/a.xml`, `glossary/b.xml`,
`glossary/extra/x.xml`. A document's `document-uri` and the names
`uri-collection` gives are in the same form, with a leading `/`, so
`doc()` accepts them back. Only XML documents are included; binary
resources are not.

A name that starts with `file:` is a folder of files on the server, not
a stored collection: see [Folders as
collections](security.md#folders-as-collections).

You only see what you may read: sub-collections you have no read grant on
are left out, and a collection, document or database you may not read
raises the same error as one that does not exist (`FODC0002`), so a query
cannot discover names it should not see.

**A collection's name must be known before the query runs.** Write it as
a string literal, or pass it as an external variable:

```xquery
declare variable $shelf external;
collection($shelf)//entry[@key = "cafe"]
```

In the shell, `\bind shelf library/books` gives it a value (see
[the shell reference](../shell.md#passing-input-to-a-query)).

A collection name built inside the query, such as
`collection(concat("lib", "rary"))`, raises `FODC0002`, because Urdr looks
up collections before the query starts.

Single documents are different: `doc()` and `doc-available()` also accept
an address the query builds, such as `doc(concat("library/books/", $id,
".xml"))`. Urdr reads such a document when the query first asks for it,
with your permissions, and counts it against the query's memory limit.
It comes from the same moment in time as everything else the query reads,
so a document stored meanwhile is not seen (decision `late-reads`). It is
a little slower than a name Urdr can see in advance, because the query
waits for the disk at that point, so prefer a literal or an external
variable where you can. Stylesheets work the same way, which lets ones
written for files, such as the TEI stylesheets, run on stored documents.

A loop of a query that opens a different document in each turn reads
them on several cores at once. Documents opened this way stand in document order
by their address, not by which was opened first: `(doc($a) | doc($b))`
and a path over several of them give `library/books/10.xml` before
`library/books/2.xml`. A `for` loop over them keeps its own order.

## Which lookups stay fast

Reading a 1 GB collection for every lookup would be slow, so Urdr checks
its indexes first, the way you'd look a word up in a book's index before
opening it, and then reads only the documents with hits (decision
`collection-reads`). That happens when the query is a path from
`collection(...)` or `doc(...)` made of child, attribute and `//` steps,
and the last step's first condition compares a value:

```xquery
collection("library/glossary")//entry[@key = "cafe"]
collection("library/glossary")//sense[@key = $word]/..
collection("library/glossary")//entry[starts-with(term, "caf")]
collection("library/glossary")//term[. = "café"]
```

Comparisons are exact and case-sensitive by default. For accent- and
case-insensitive matching, use the `fold` collation,
`urn:urdr:collation:fold` (decision `fold-collation`). It treats
`CAFÉ`, `café` and `cafe` as equal, and the value index still
answers:

```xquery
declare default collation "urn:urdr:collation:fold";
collection("library/glossary")//term[. = "cafe"]
```

```xquery
collection("library/glossary")//entry[starts-with(term, "caf", "urn:urdr:collation:fold")]
```

The fold ignores language rules, so `é` equals `e`. To sort results the
French way, order them with the French collation:
`order by $e/term collation "http://www.w3.org/2013/collation/UCA?lang=fr"`.

`declare default collation` sets the collation for the whole query,
except for the functions of library modules it imports: a module has
the default collation it declares itself. To
give just one part of a query its own default, wrap that part in the
Urdr pragma `urdr:default-collation` (a pragma is a note in `(# ... #)`
that tells Urdr how to run the expression after it). Comparisons,
string functions such as `starts-with`, `order by` and `group by` inside
the braces use that collation; the rest of the query keeps its own:

```xquery
(# urdr:default-collation urn:urdr:collation:fold #) {
  collection("library/glossary")//entry[term = "cafe"]
}
```

A collation Urdr does not know stops the query with `XQST0038` (see
[Collations](../query/collations.md)).

When the query only looks down from the nodes it finds (child,
attribute and `//` steps, values, counts, sorting), Urdr goes one step
further and reads only the found nodes with what they contain, plus the
elements around them, instead of their whole documents (decision
`partial-reads`). It is like copying just the glossary entry you
looked up instead of photocopying the whole volume. Functions the query
declares itself count too: Urdr checks their bodies the same way. A
query that steps sideways or up from a found node (`..`,
`preceding-sibling::`, `root()`, `ancestor::`), in its body or in one of
its functions, gets whole documents as before, so its answers never
change.

Since 0.7.0 the same holds for a query's *context document*, the one it
runs on when it says only `//entry[@id = "e5"]` without naming a document.
Urdr reads it in part when the query looks at it only through such paths
and an index answers them. The first such search of a 20 MB document took
26 ms instead of 380 (measured 29 Dec 2026). A search reads a document
below 256 KB whole anyway, which takes a few milliseconds (decision `context-reads`).

Sorting the hits and keeping the first few is fast too, as long as it
is written as one `for` over the lookup, ordered by the found node's own
value: `(for $t in collection("library/glossary")//term[starts-with(., "co",
"urn:urdr:collation:fold")] order by string($t) collation
"http://www.w3.org/2013/collation/UCA?lang=fr" return
$t)[position() le 50]`. The index already knows every term's text, so
Urdr picks the first 50 from it and reads only those.

The collection can also sit in a variable first. Urdr looks through a
`let`, a `declare variable` or a function parameter bound to
`collection(...)` or `doc(...)`, so these two queries do the same work
and both use the index:

```xquery
collection("library/glossary")//entry[@key = "cafe"]
```

```xquery
let $glossary := collection("library/glossary")
return $glossary//entry[@key = "cafe"]
```

The same holds for `for $d in collection(...) return $d//entry[...]` and
for full-text searches such as `ft:search($glossary//term, "cafe")`.
Two cases still read everything: a variable with a declared type
(`let $glossary as document-node()* := collection(...)`), and a variable
that holds a path from the collection (`let $terms :=
$glossary//term`) when it is used more than once or inside a loop.
Drop the type, or write the path out where it is used, and the index
answers again.

Other queries still work, but read every document of the collection: for
example a condition the indexes cannot answer, such as
`contains(@key, "r")`. Urdr reads such a collection one document at a
time and puts each back before it takes the next, like someone going
along a shelf book by book (decision `collection-pieces`). So the
collection may be much larger than the server's memory.

This is fastest when the query is done with a document when it goes on
to the next. A loop, a path, a count or a sum is:

```xquery
sum(for $d in collection("library/glossary") return count($d//entry[contains(., "tea")]))
```

Some queries must hold many documents at once: those that return whole
documents, sort them (`order by`), group them (`group by`) or turn them
around (`reverse`). When the documents no longer fit in the query memory
limit (`--max-query-memory`, 2 GiB by default), Urdr puts some back and
reads them again when the query needs them (decision
`documents-put-back`). The query gives the same answer, only more
slowly. To keep it fast, take what you need from each document before you
sort or return it, such as `string($d/doc/@id)`: a text does not hold its
document.

Queries in an open transaction, queries that change stored documents and
stylesheets still read everything before they start. If that does not fit
in the limit, they stop with `urdr:LIMT0001`. So does any query that
needs a single document larger, as stored, than the limit.

Fetch a large result without long breaks. If Urdr put documents back, the
result reads them again as you fetch it, and it can do so only while you
keep going: after five minutes in which nothing was read, the rest of
the result may end with an error, and you run the query again.

`EXPLAIN` shows which kind you have: a fast lookup shows an `IndexScan`
with `From` and `Value-index` lines.

## Over the server

All of this works in queries sent over the server, the HTTP API and the
shell, with no context document needed. Clients that set a context
document can still use `collection()` and `doc()` in the same query.
