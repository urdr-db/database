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

> **Where to set these today.** Collection settings and declared indexes
> are set through the Rust API (`urdr-catalog`) by programs that embed
> Urdr. The server, shell and HTTP API cannot create indexes yet. This
> page will say so when that changes.

To see whether a query uses an index, ask for its plan: `\explain QUERY`
in the shell (the HTTP API has no plan route yet).

To see which indexes your collections have, run `\indexes DB` in the
shell, or `\indexes DB COLLECTION` for one collection. It shows whether
each keeps a value index, whether an import deferred it, and its
full-text indexes with their definitions; Studio's index screen and the
clients' `list_indexes` / `listIndexes` show the same (decision
[`list-indexes`](../decisions/list-indexes.md)). Range indexes are not
listed yet.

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

**Setting:** `CollectionSettings::path_index` (default `true`). Turning it
off removes the value index for that collection; the path index stays.
Turn it off for a collection you only ever fetch whole documents from, to
save disk space and load time.

**Big imports:** an import of 16 MB of XML or more turns the value index
of each collection it fills off while it stores the documents, and builds
it in one step at the end, which is several times faster than adding
each document's values one by one (decision
[`bulk-import`](../decisions/bulk-import.md)). Think of filing a stack of
cards: sorting the whole stack once and slotting it in beats walking to
the drawer for every card. Meanwhile each document can be queried as soon
as it is stored, and lookups in those collections give the same answers,
only more slowly. An import cut short leaves the index off until the
database has been idle for five minutes or next opens, or until
`\reindex` in the shell (`Session::build_value_indexes`) builds it.
`urdr import --no-bulk` keeps the index on throughout. Embedding
programs can do the same as an import with
`Session::defer_value_index` before storing and
`Session::build_value_indexes` after.

Building the index at the end pauses every write to the whole database,
not just the collection being imported, like a shop closing its doors
while it restocks one shelf. So it needs `manage` on the database, the
same right compacting needs; `write` on the collection is enough only to
turn the index off and store documents. An import by a user without
`manage` keeps the index entry by entry (engine), or leaves the build to
the server's five-minute idle build (client and shell).

**Also per collection:** `CollectionSettings::collation`, the default
sort order for the collection's indexes (see
[`docs/query/collations.md`](../query/collations.md)).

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

**API:** `Catalog::create_index`, `drop_index`, `indexes`. Full reference:
[`docs/storage/indexes.md`](../storage/indexes.md).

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

## Bulk imports: building the value index at the end

Keeping the value index up to date for every stored document is the
biggest cost of a large load. A program that loads a lot at once can
**defer** a collection's value index instead: documents are then stored
without value entries, and the index is built once at the end, the same
bulk way as a rebuild. While it is deferred, every document is visible as
soon as it is stored and queries in that collection still give correct
answers, but take the slower path-index route, as with `path_index` off.
If the server stops before the build, the next open of the database
finishes it.

**API (Rust only):** `Catalog::defer_value_index(collection)` turns it
off, `Catalog::build_value_indexes()` builds every deferred index, and
`CollectionInfo::values_deferred` shows the state. `urdr import` and
`\import` do this for you for imports of 16 MB or more (see
[Indexes on big imports](#value-index-automatic-can-be-switched-off)
above), and `\indexes DB` in the shell shows a deferred index as
"deferred until `\reindex`" (decision `bulk-import`).
