# Indexes

An **index** is a lookup table the database keeps next to your data, like
the index at the back of a book: instead of reading every page to find
"Prague", you look it up and jump straight to the pages. Indexes make
queries fast, and they cost disk space and some time on every write,
because each stored document updates them in the same transaction.

Urdr has four kinds. Two are automatic and need no setup; two you declare.

| Index | On by default | Answers | You configure |
| --- | --- | --- | --- |
| Path index | always | "which nodes are at `//entry/term`?" | nothing |
| Value index | yes, per collection | "which `term` equals `café`?" | on or off per collection |
| Range index | no, declared | "which entries are dated 1850 to 1859?", sorted lookups | target, key fields, types, collation |
| Full-text index | no, declared | "which examples contain the phrase *open sea*?" | see [Full-text search](full-text.md) |

> **Where to set these.** Every tool but the HTTP API declares and drops
> indexes and switches a collection's value index (decision
> [`index-admin`](../decisions/index-admin.md)): Studio's index screen
> (**Settings → Indexes**), the shell (`\create-range-index`,
> `\create-fulltext-index`, `\value-index`, see
> [the shell reference](../shell.md#indexes-from-the-shell)), the Rust
> client (`create_range_index`, `set_value_index`), the TypeScript client
> (`createRangeIndex`, `setValueIndex`) and the Rust API for programs
> that embed Urdr. Each needs `manage` on the collection. The HTTP API
> stays a data API and has no index routes (decision
> [`http-scope`](../decisions/http-scope.md)).

To see whether a query uses an index, ask for its plan: `\explain QUERY`
in the shell (the HTTP API has no plan route yet).

To see which indexes your collections have, run `\indexes DB` in the
shell, or `\indexes DB COLLECTION` for one collection. It shows whether
each keeps a value index, whether an import deferred it, and its
full-text and range indexes with their definitions; Studio's index
screen and the clients' `list_indexes` / `listIndexes` show the same
(decision [`list-indexes`](../decisions/list-indexes.md)).

## Path index (always on)

Urdr lists every distinct route from a document's root to an element or
attribute, such as `glossary/entry/@key`, and files every node under
its route. A query such as `//entry/term` then reads only the nodes it
needs instead of walking whole documents. Names are matched by namespace
and local name, never by prefix.

There is nothing to configure. Cost: about 0.13 times the XML's size in
the dictionary benchmark.

## Value index (automatic, can be switched off)

Every element and attribute value is indexed under its path, so a lookup
on any path, even one nobody declared, is fast. This is what lets
`//term[. = "cafe"]` find `CAFÉ`: values are stored in a **folded**
form, meaning accents removed and case ignored, and an exact lookup then
re-checks the original spelling when the query asks for it.

Details worth knowing:

- Values longer than 200 bytes are indexed by their first 200 bytes; a
  longer query value is double-checked against the document.
- "Wrapper" elements, which hold only other elements and whitespace (such
  as `entry` or `form` in a dictionary), are not indexed by value. Nobody
  looks up the whole indented text of an entry, and in a test dictionary
  these entries took 45% of the index.

**Setting:** on by default. Turn it off with the switch on Studio's index
screen, `\value-index DB COLLECTION off` in the shell or
`set_value_index` / `setValueIndex` in the clients
(`CollectionSettings::path_index` or `Session::set_value_index` in Rust).
Lookups in the collection then use the path index at once, with the same
answers, more slowly; the path index stays. Its entries are dropped, and
their disk space comes back, at the next value index build. Turn it off
for a collection you only ever fetch whole documents from, to save disk
space and load time.

Turning it back on builds it from the documents, the same way as after a
big import (below): at once if you also have `manage` on the database,
because writes to the whole database wait while it is built; otherwise
the server builds it once the database has been idle for five minutes,
and the index lists show it as deferred until then.

**Big imports:** an import of 16 MB of XML or more turns the value index,
full-text indexes and range indexes of each collection it fills off while
it stores the documents, and builds them in one step at the end, which is several times faster than adding
each document's values one by one (decision
[`bulk-import`](../decisions/bulk-import.md)). Think of filing a stack of
cards: sorting the whole stack once and slotting it in beats walking to
the drawer for every card. Meanwhile each document can be queried as soon
as it is stored, and lookups and full-text searches in those collections
give the same answers, only more slowly: they read the text instead of an
index. An import cut short leaves the index off until the
database has been idle for five minutes or next opens, or until
`\reindex` in the shell (`Session::build_value_indexes`) builds it.
`urdr import --no-bulk` keeps the index on throughout. Embedding
programs can do the same as an import with
`Session::defer_value_index` before storing and
`Session::build_value_indexes` after.

**One big document:** a single document of more than 16 MB is stored a
piece at a time, so storing it does not need memory for the whole of
it. Its full-text and range entries are added just after its store
commits, again a piece at a time; until then, searches and range
comparisons in its collection read the text, with the same answers. A
range index whose key looks outside the node it indexes (`../@id`,
`root()`, `//x`) needs the document read whole for that step, so on a
document of several GB prefer keys that look only down, such as
`@when` or `form/orth`.

Building the index at the end pauses every write to the whole database,
not just the collection being imported, like a shop closing its doors
while it restocks one shelf. If a backup of the database is running, the
build waits for it to end first. It needs `manage` on the database, the
same right compacting needs; `write` on the collection is enough only to
turn the index off and store documents. An import by a user without
`manage` keeps the index entry by entry (engine), or leaves the build to
the server's five-minute idle build (client and shell).

**Collation per collection:** `CollectionSettings::collation` is stored
in the Rust API but nothing reads it yet, so no tool offers it. For a
range index in a language's order, give the key field its own collation
(below, and [`docs/query/collations.md`](../query/collations.md)).

## Range indexes (declared)

A range index knows what a value *means*: a date, a number, or a word in
a language's alphabetical order. That lets it answer "between" and
"sorted" questions by reading one slice in order, like a phone book.

A definition has:

- **Target:** the nodes to index, such as `//entry`.
- **Key fields:** one or more, each an expression relative to the target
  (`@date`, `form/orth`, `sense/@n`) and a type: `xs:string` (with an
  optional collation, for example Czech order, where `ch` sorts after
  `h`), `xs:integer`, `xs:decimal`, `xs:double`, `xs:date`,
  `xs:dateTime` or `xs:boolean`. Several fields make a composite key,
  compared field by field.

A node whose value does not fit the type (`'x'` for an integer) is simply
left out of that index. An expression that raises an error refuses the
store of the document, so a broken definition cannot silently miss data.
This includes a key that calls a function which calls itself without
end: it stops with `urdr:INDX0001` and the store is refused, instead of
using up the stack and stopping the whole server, as it could in
earlier versions.

A range index is used by queries whose context is a document of its
collection, where its answer is exact; `\explain` shows a `RangeScan`
when it is.

**Declaring one:** **New range index** on Studio's index screen,
`\create-range-index DB COLLECTION NAME TARGET TYPE:EXPR ...` in the shell
(for example `\create-range-index dict haller dates //entry date:@date`),
`create_range_index` / `createRangeIndex` in the clients, or
`Session::create_index` in Rust. Dropping one: `\drop-range-index`,
`drop_range_index` / `dropRangeIndex`, `Session::drop_index`. Full
reference: [`docs/storage/indexes.md`](../storage/indexes.md).

## Rebuilds

You never rebuild an index by hand. Each index records the version of its
layout and of its folding rules; when you open a database built by an
older Urdr, the out-of-date indexes are rebuilt before it is used.

The value index is rebuilt from the documents in bulk: its entries are
sorted (in temporary run files next to the database once they outgrow
64 MiB of memory), written page by page and swapped in at once. Other
work waits while that runs. For 100 MB of dictionary XML it takes about
14.5 s (decision `bulk-import`).

Builds use several threads: helper threads read and cut up the documents
while one thread writes the index, so the result on disk is the same
however many there are (decision `parallel-builds`). That holds for the
value index rebuild and for full-text index builds. By default a build
uses as many threads as the machine runs at once, at most 8. Set
`[indexes] build_threads` in `urdr.toml` (or `--index-build-threads`) to
choose another number, up to 64: fewer leave more of the CPU to queries
while an index is built, more finish it sooner. See
[Configuration](configuration.md).

The value index layout changed to version 4 on 22 Nov 2026 (#278), so a
database made by an earlier build rebuilds its value index the first
time it opens: about 60 s for the 1 GB dictionary.

## Checking the indexes

An index that said something else than your documents would give wrong
answers without an error, like a book whose index names the wrong pages.
Urdr changes an index together with the document it describes, so that
should never happen. To make sure, for example after a disk failed or when
an answer looks wrong, ask Urdr to compare them:

```sh
URDR_PASSWORD=... urdr check --ca server.crt library
# checked library: 5 documents, 17868805 index entries in 4.9 s: no problems
```

`\check library` in the shell does the same, as do **Check indexes** in a
database's menu in Studio (from 0.8.0) and `check_indexes` and
`checkIndexes` in the clients. It reads the whole database, changes
nothing, and needs `manage` on it. Queries and changes go on meanwhile; the
check covers the database as it was when it began. Since 0.7.1 one
check runs at a time on a server, whichever database it is for, and another
waits until it has ended. That protects the server's memory: a check holds
several whole documents at once, and the
[memory limits for queries](configuration.md#memory) do not count them. In
0.7.0 nothing limited how many ran together, so update a server where
people you do not fully trust have `manage` on a database. Indexes that wait to be
built after an import are named instead of checked, because queries do not
use them yet. The full-text and range entries of a document of more than
16 MB that was stored a moment ago and is not indexed yet are left out
too.

`urdr check` ends with exit code 0 when everything matches, 1 when
something does not, and 2 when the check could not run, so a scheduled
script can tell you. There is nothing to set. The server and the client
both need 0.7.0 (protocol 1.21).

If something does not match, there is a line for each index and document
(the first 1,000 at most, then how many more there are):

```
full-text index entries, letters/0412.xml: 311 entries stored, 312 expected
```

Please [report it](https://github.com/urdr-db/database/issues): it is a bug
in Urdr or a sign of a failing disk. Then build the index again:

| Index | How |
| --- | --- |
| Value index | Switch it off and on: `\value-index DB COLLECTION off`, then `on` |
| Range or full-text index | Drop it and declare it again; `\indexes DB` shows its definition |
| Path index | [Export](backups.md#exporting-as-plain-files) the database and import it into a new one |

A line that starts with `document` says that the document itself cannot be
read. Restore it from a [backup](backups.md). A line without a document
names entries that no document has any more; the same steps remove them,
or, when the index is gone too, exporting and importing the database.

A range index is also reported when its key gives another value each time
it is worked out, for example because it asks for today's date. Such an
index cannot answer queries rightly: declare it with a key that depends on
the document only.

## Bulk imports: building the value index at the end

Keeping the value index up to date for every stored document is the
biggest cost of a large load. A program that loads a lot at once can
**defer** a collection's value index instead: documents are then stored
without value entries, and the index is built once at the end, the same
bulk way as a rebuild. The collection's full-text and range indexes wait
too, and are built at the same time, each in key order. While they are
deferred, every document is visible as soon as it is stored and queries in
that collection still give correct answers, but take the slower route:
value lookups go through the path index, as with `path_index` off,
full-text searches read the text, and range comparisons walk the nodes.
If the server stops before the build, the next open of the database
finishes it. The build reads each document once for all of these indexes
and needs the database to itself: it answers "busy" while a transaction
or a query's results are still open, and if a document is stored in that
collection while it runs, the indexes stay deferred, with correct answers
by the slower route, until the next build.

**API:** the clients' `defer_value_index` / `deferValueIndex` turn it
off and `build_value_indexes` / `buildValueIndexes` build every deferred
index; Studio's index screen has **Defer for an import** and **Build
now**, and a collection's menu in Browse has **Defer value index for an
import…** for anyone who may write it. In Rust, `Catalog::defer_value_index(collection)`,
`Catalog::build_value_indexes()`, `CollectionInfo::values_deferred` and
`CollectionInfo::indexes_deferred`. `urdr import` and
`\import` do this for you for imports of 16 MB or more (see
[Indexes on big imports](#value-index-automatic-can-be-switched-off)
above), and `\indexes DB` in the shell shows a deferred index as
"deferred until `\reindex`" (decision `bulk-import`).
