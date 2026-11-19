# Indexes (`urdr-index`, P1-14)

## Path summary and path index (P1-14a, always on)

**What it is.** A *path summary* lists every distinct route from the
document node down to an element or attribute, such as
`TEI/text/body/entry/@num`, and gives each a small number, its path ID.
The *path index* files every element and attribute under its path ID. A
query whose path is known reads exactly the nodes it needs instead of
walking whole documents.

**Name lookups** (`//lemma`) do not have their own index (decision 41,
Martin's choice): the summary is small and held in memory, so the index
finds every path ending in `lemma` and merges their entry lists. This
keeps one index entry per node instead of two.

Names match on namespace URI and local name, never on the prefix
(invariant 22).

| Tree | Key | Value |
| --- | --- | --- |
| `idx.paths` (not versioned) | `i` + path ID | parent path ID, kind, URI, local name |
| | `p` + parent path ID + kind + URI + local name | path ID |
| `idx.path` (versioned) | path ID (4) + document ID (8) + ORDPATH label | empty |

The summary only grows, like the name dictionary: a path added by a
transaction that aborts stays, with no entries. Its entry is logged before
any entry that uses it can commit. Path ID 0 is the document node.

Entries are versioned (`urdr-txn`), and the catalog adds and removes them
in the same transaction as the document (invariant 9), so every snapshot
sees an index that matches its data.

**API.** `PathIndex::find(snapshot, steps, doc)` takes a path of `/` and
`//` steps with name tests (wildcards allowed) and returns postings
(document ID and label) in document order; `match_paths` and `lookup`
split this into the summary step and the read. Wiring it into the planner
as an index rule (P1-02) is the next step.

**Tests.** `crates/urdr-catalog/tests/path_index.rs` stores, replaces and
deletes random documents in random transactions, some aborted, and after
each step checks that every path's entries and two name queries equal a
full scan of the stored documents, for the current snapshot and every
older one.

## Path-value index (P1-14b)

The value index answers "which nodes on this path have this value", for
queries such as `//lemma[. = "všemír"]` or `//@xml:id = "h12"`. Every
element and attribute gets one entry (decision 42), filed under its path
from the path summary, in the versioned tree `idx.value`. The key is:

| Bytes | Content |
|-------|---------|
| 4 | path ID, big-endian |
| 1 | key form: `0` exact, `1` folded |
| n | the string value, cut to at most 200 bytes on a character boundary, with `0x00` written as `0x00 0xFF` |
| 2 | terminator `0x00 0x00` |
| 8 | document ID, big-endian |
| rest | the node's ORDPATH label |

**Folded keys.** A node is also findable by its folded value
(`urdr_collation::fold`, decision 43): accents removed and case folded,
so `vsemir` and `VŠEMÍR` find `všemír`. When the value is already its own
fold (`vsemir`, `12`), there is no second entry; the exact entry carries a
flag saying it also answers folded lookups. A folded lookup folds its input
and reads both the folded entries and the flagged exact ones, so each node
is found once. The index records the `FOLD_VERSION` it was built with in
the tree `idx.value.meta`; when the catalog opens a database whose index
was built with another version (or before folded keys existed), it
rebuilds the whole value index in one transaction.

The escaping keeps keys in value order, so a value that is a prefix of
another sorts first. The entry's one-byte value holds flags: bit 0 says the
value was cut, bit 1 (exact entries) says the value is its own fold. A lookup for a value of 200 bytes or less only matches entries that
were not cut, and is exact. A longer lookup value only matches cut entries
with the same first 200 bytes; those hits are marked `certain: false`, and
the caller re-checks the node in the document.

Like the path index, entries change in the same transaction as the
document. Collections can turn the value index off with the existing
`path_index` setting; the path index itself stays on.

**API.** `ValueIndex::eq(snapshot, paths, value, form, doc)` and
`starts_with(snapshot, paths, prefix, form, doc)` return `ValueHit`s
(posting plus `certain`), where `form` is `KeyForm::Exact` or
`KeyForm::Folded`; `find_eq(snapshot, path_index, steps, value, form, doc)`
first matches the steps against the path summary.

**Tests.** `crates/urdr-catalog/tests/path_index.rs` also checks, after
each random step and for every snapshot, that `eq` for every path and value
equals a full scan of the stored documents, and that folded `eq` (in
lower and upper case) and folded prefix searches equal the scan grouped by
folded value, each node once. `catalog.rs` finds the Haller headword
`všemír` exactly and as `VSEMIR`, checks the per-collection opt-out, and
checks the rebuild when the fold version is missing.

## Declared range indexes (P1-14c)

A declared index is one a user sets up on a collection so that the
database knows what a value means: a date, a number, or a string in a
collation's order. `entry[@date ge '1850-01-01' and @date lt '1860-01-01']`
then reads one slice of the index in order.

**Definition** (`RangeIndexDef`): a target path (`//entry`) and one or
more key fields, each an XQuery expression and a type (`xs:string` with an
optional collation, `xs:integer`, `xs:decimal`, `xs:double`, `xs:date`,
`xs:dateTime`, `xs:boolean`). Several fields make a composite key, compared
field by field. The catalog stores definitions per collection
(`Catalog::create_index`, `drop_index`, `index`, `indexes`) and builds a new
index for the documents already in the collection in the same transaction.

**Computed keys** (decision 51). Each expression runs with the target node
as context item, and its atomized values are cast to the field type. The
index layer sits below the XQuery engine, so it calls a `KeyEvaluator`
that the engine hands to the catalog with `Catalog::set_key_evaluator`.
Until then the catalog uses `SimpleKeyEvaluator`, which accepts plain
relative paths (`.`, `form/orth`, `@date`, `sense/@n`). A node with several
values per field gets one entry per combination (at most
`MAX_KEYS_PER_NODE`); a node with no value for a field, or a value that
does not cast (`'x'` for an integer, NaN), is not indexed under that key.
An expression that raises an error refuses the store of the document, and
refuses the index if a stored document triggers it.

**Keys** live in the versioned tree `idx.range`:

| Bytes | Content |
|-------|---------|
| 8 | index ID, big-endian |
| n | each field's key, self-delimiting |
| 8 | document ID, big-endian |
| rest | the node's ORDPATH label |

Field keys sort like the typed values:

- strings: the collation's sort key (UTF-8 bytes for codepoint), cut to
  200 bytes, with `0x00` escaped as `0x00 0xFF` and ended by `0x00 0x00`;
- numbers (all three numeric types share one form, so `120`, `120.0` and
  `1.2E2` are equal): a sign byte, then a biased 4-byte decimal exponent
  and the significant digits ending in `0x00`, all inverted for negative
  numbers; `-INF` and `INF` sort first and last;
- dates and date-times: the instant in UTC (a value without a timezone is
  taken as UTC) as seconds and nanoseconds;
- booleans: one byte.

The entry value holds a flag (bit 0: a string field was cut) and the
label. A side tree `idx.range.docs` (index ID, document ID, entry key)
finds a document's entries when it is replaced or deleted, without running
the key expressions again. `idx.range.meta` records `SORT_KEY_VERSION`;
when the catalog opens a database built with another version, it rebuilds
every declared index.

**In the engine.** `Session::create_index` and `drop_index` declare and drop
an index (`urdr:INDX0001` for an invalid target or key expression, or a
key expression that fails on a stored node). The engine sets its
`XQueryKeys` evaluator when it opens a catalog, so keys are any expression
the XQuery evaluator supports. How queries use the index is in
[`docs/query/evaluation.md`](../query/evaluation.md#range-indexes).

**Lookups.** `RangeIndex::range(snapshot, handle, lower, upper, doc)` takes
`std::ops::Bound`s over values for the first fields (fewer than all is a
prefix bound) and returns each matching node once, in document order.
Bound values are cast to the field types. A hit next to a bound whose key
was cut is marked `certain: false` for the caller to re-check.

**Tests.** `crates/urdr-catalog/tests/range_index.rs` stores, replaces and
deletes random documents in random transactions, some aborted, declares an
integer, a string and a composite index part way through, and after each
step checks inclusive, exclusive, open and prefix ranges against a full
scan, for the current snapshot and every older one. A second test plugs in
its own evaluator, and checks that failing expressions refuse the index
and the store, and that dropping the index removes its entries. Unit tests
check that number and date keys sort like their values.

## Still to come

- Online builds for existing collections, and `EXPLAIN` showing an index
  for every dictionary query.
