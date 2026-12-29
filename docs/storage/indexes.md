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
| `idx.path` (versioned) | path ID (4) + document ID (8) + label of the list's first node | the labels of the list's other nodes |
| `idx.path.meta` (versioned) | `layout` | entry layout version |

**Lists per document** (decision `path-index-lists`). A document's nodes on one path are
stored together: each entry's key holds the first node's label, and its
value the labels of the nodes after it, in document order, each written
as the length of the prefix it shares with the label before it and the
rest. A list holds at most 768 bytes of labels, and never more than fits
in a B+tree entry beside its key (a deep node's label makes the key
long); a longer one continues in the next entry, keyed by its own first
label. An edit changes single labels in a list and may cut or join lists
(below), so removing a document looks its lists up by path and document.
Sibling labels share most of their bytes, so a node costs about
three bytes instead of a key of its own: in the 10 MB dictionary the
path index went from 1.01 to 0.13 times the XML size, and the load got
30% faster. The layout version in `idx.path.meta` makes the catalog
rebuild an index of an older layout when it opens.

The summary only grows, like the name dictionary: a path added by a
transaction that aborts stays, with no entries. Its entry is logged before
any entry that uses it can commit. Path ID 0 is the document node.

Entries are versioned (`urdr-txn`), and the catalog adds and removes them
in the same transaction as the document (invariant 9), so every snapshot
sees an index that matches its data.

**Edits** (U-08, decision `partial-writes`). For a new version of a document
`DocEdit` finds the elements and attributes whose entries may differ: for
the path index those that are new or gone, and everything below an element
with a new name, since their paths changed too. `PathIndex::edit` works out
the old and the new entry of only those. A changed entry is made in the
list it is in (`lists.rs`): the last one that starts at or before its label.
A list that grows past 864 bytes is cut into even pieces, one that shrinks
below 192 takes in the next, and an empty one is deleted.

An edit made from only parts of the document (U-10, decision `edit-reads`)
first asks `DocEdit::reach` whether those are enough for the indexes. For
each element above the changes, which it has without all of its content, the
value index must hold a wrapper marker, before and after, and no range
index may have an entry for it, nor may a full-text index have it as a
unit. Otherwise the catalog reads that element
whole and works the edit out on that.

**A document in batches.** A large document is stored a batch of
records at a time (`NodeStore::write_doc`), so its records are never in
memory together. `PathIndex::entries` collects its entries meanwhile:
each batch's nodes get their paths as above, the open elements carrying
over between batches, and each (path, label) pair goes to an external
sorter that keeps 64 MB at most in memory and writes sorted runs to
`~sort-paths-N` files in the database directory beyond that. At the end
the runs are merged and cut into the same lists, under the same keys, as
`PathIndex::add` writes for the whole document.

**API.** `PathIndex::find(snapshot, steps, doc)` takes a path of `/` and
`//` steps with name tests (wildcards allowed) and returns postings
(document ID and label) in document order; `match_paths` and `lookup`
split this into the summary step and the read. Wiring it into the planner
as an index rule (P1-02) is the next step.

**Tests.** `crates/urdr-catalog/tests/path_index.rs` stores, replaces and
deletes random documents in random transactions, some aborted, and after
each step checks that every path's entries and two name queries equal a
full scan of the stored documents, for the current snapshot and every
older one. `crates/urdr-catalog/tests/catalog.rs` stores 3,000 nodes on
one path, replaces and deletes them, and rebuilds an index whose layout
version is missing; a unit test in `path.rs` round-trips and splits
label lists and rejects damaged ones.

## Path-value index (P1-14b)

The value index answers "which nodes on this path have this value", for
queries such as `//lemma[. = "všemír"]` or `//@xml:id = "h12"`. Every
element and attribute is filed under its path from the path summary, in
the versioned tree `idx.value` (decisions 42 and 74).

**Entries keyed by the folded value.** A node is findable by its folded
value (`urdr_collation::fold`, decision 43): accents removed and case
folded, so `vsemir` and `VŠEMÍR` find `všemír`. The nodes of one document
on one path with the same folded value share an entry (decision `value-index-lists`). Its
key is:

| Bytes | Content |
|-------|---------|
| 4 | path ID, big-endian |
| 1 | `1` (a value entry), or `3` for a value filed apart (below) |
| n | the folded value, cut to at most 200 bytes on a character boundary, with `0x00` written as `0x00 0xFF` |
| 2 | terminator `0x00 0x00` |
| 1–9 | document ID: a length byte, then its big-endian bytes without leading zeros, so IDs sort like numbers |
| rest | the first node's ORDPATH label |

The value lists the nodes in document order. Each node after the first
starts with its label, written as the length it shares with the previous
label, the length of the rest and the rest (as in the path index). Then
come a flag byte and, when bit 1 is set, the exact value's length and
bytes. Bit 0 of the flags says the folded value was cut, bit 1 says the
exact value differs from the folded one and follows, and bit 2 says that
stored exact value was cut too. A node whose value is already its own fold
(`vsemir`, `12`) takes only the flag byte. An entry whose list passes 768
bytes is closed, and the next node starts a new one; so does a node that
would not fit in the entry with it. A key holds up to 200 bytes of the
value and a node up to 200 more of its exact value, so a list just under
768 bytes, its next node and its key could together pass the B+tree's
limit of 987 bytes for key and value; a document with a few long values
that started the same and had capitals failed to store that way.

Sharing entries matters in a dictionary, where the same short values come
back thousands of times in one document: a comma in its own element, or a
usage label such as `zř.`. Before decision `value-index-lists` every node had its own
entry, which cost about 57 bytes for a value of 10.

**Values filed apart.** The keys of most values are a lower bound on
where the values sort in the root UCA order and in Czech, Slovak and
English (`urdr_collation::FoldedBound`, decision `prefix-early-stop`), so
a top-N prefix lookup can stop reading early (see "Top-N lookups" in
`docs/query/evaluation.md`). A few values sort before what their keys say:
those with a combining Latin letter (U+0363 to U+036F and a few more,
written above another letter in older texts, as in `uͦ`), which folding
drops but the collations sort as a letter; those with an isolated Arabic
vowel mark, which folds to a space but sorts before it; and those whose
folded key has a `ch` that is not a plain `c` and `h` side by side
(`čh`), which Czech and Slovak do not sort as the letter `ch`.
`FoldedBound::breaks` tells them, and they take the byte `3` instead of
`1`. Every lookup reads both, so they are found like any other value; a
lookup that stops early reads all of the apart ones.

**Lookups.** A folded lookup folds its input and reads the keys equal to it.
An exact lookup reads the same keys and compares the stored exact value,
so `Všemír` and `všemír` are told apart. An exact prefix search reads the
keys starting with `fold_prefix(prefix)` (the folded prefix without its
last character, because canonical composition can change the end of a
folded prefix) and compares the exact values. A lookup whose value fits in
200 bytes is decided by the index. When only the first 200 bytes of a value
are stored and the query is longer, matching nodes are returned with
`certain: false`, and the caller re-checks them in the document.

**Wrapper elements.** An element whose children include an element and
whose own text is only whitespace (`entry`, `form` or `division` in a
dictionary) has no value entry. Its string value is all its descendants'
text run together with the indentation, which nobody looks up, and in the
10 MB test dictionary these entries took about 45% of the index. It gets a
marker instead: path ID, the byte `2`, document ID and the first label,
with the labels of the document's other wrappers on that path listed in
the value like the path index's lists. Every lookup on its path returns the markers on that path as
`certain: false`, so answers stay complete once the caller re-checks them;
only lookups on wrapper paths get slower. Elements with their own text,
including mixed content such as `<lemma><usg>zř.</usg> prospůst</lemma>`,
keep their value entries.

A document's entries are made in one pass over its records, in document
order: text is appended to one buffer as it comes, each open element
remembers where in it its text starts and whether it has a child element
or a child text with more than whitespace, and when the element ends its
string value is the buffer from that point on. Path IDs come from the
path index once per name under each parent path. Each node's key head,
label and flags go into one shared buffer, and the nodes are sorted by
their places in it, so a document's hundreds of thousands of nodes cost
no allocation each; on the 104 MB XMark document this took storing it
from about 6.2 to 5.4 s.

The escaping keeps keys in value order, so a value that is a prefix of
another sorts first. The tree `idx.value.meta` records the `FOLD_VERSION`
and the entry layout version the index was built with; when the catalog
opens a database whose index was built with another fold, another layout
(the current one is 4, which files values apart), or before folded keys
existed, it rebuilds the
whole value index from the documents (below), then records the versions
in a transaction. A crash before that record means another rebuild at the
next open.

Like the path index, entries change in the same transaction as the
document. A document's entries are written in key order with
`VTree::put_sorted` (`docs/storage/mvcc.md`), one walk and one latch for
each leaf rather than for each entry. Collections can turn the value index off with the existing
`path_index` setting; the path index itself stays on.

**Deferred for a bulk import** (decision `bulk-import`, the one exception
to invariant 9). `Catalog::defer_value_index(collection)` marks the
collection in the plain tree `catalog.values-deferred`. While the mark
stands, `store_xml` writes no value entries for the collection's
documents, removing a document leaves its old entries, and
`CollectionInfo::has_value_index()` is false, so the engine answers the
collection's value lookups from the path index and the documents, as for
a collection with `path_index` off. Each document is still visible as
soon as its transaction commits. `Catalog::build_value_indexes()` then
rebuilds the entries of every marked collection from its documents,
keeping the current entries of the other indexed collections and
dropping those of documents that are gone, and clears the marks. The
marks are cleared after the swap while transactions are still held off,
so no document can be stored in between without entries, and the
clearing is logged after the swap, so it is never durable without it.
The mark is not transactional: an import's aborted transactions leave
it, and so does a crash; `Catalog::open` builds what is still marked.

The mark of `defer_value_index` also defers the collection's full-text
and range indexes (mark value `[1]`; the empty value that
`set_value_index` writes, and every mark written before, defers the value
index alone). While it stands, `store_xml` writes no full-text or range
entries for the collection either, removing a document removes none, and
`CollectionInfo::indexes_deferred` is true, so the engine neither rewrites
the collection's `ft:search` calls into index scans nor uses its range
indexes: searches read the units' text (`FullTextHandle::search_units`)
and comparisons walk the nodes, with the same answers.

`build_value_indexes` builds all of it in one pass over the documents
(`crates/urdr-catalog/src/build.rs`). Each document of a marked
collection is read back once, as stored, and decoded once on a helper
thread (decision `parallel-builds`), which finds in that one decoded
document its value entries (`DocValues::of`), its words in each full-text
index (`FullTextReader::read`) and its keys in each range index
(`RangeKeys::entries`, with an evaluator from
`KeyEvaluator::for_threads`). The calling thread takes the results back
in document order, 16 documents later, and hands them to three kinds of
builders:

- the value entries go to the value index's sort (`ValueRebuild::push`);
- each full-text index was cleared first and gets its words through
  `FullTextBuild::add_words`, whose postings go straight into packed
  shared records, in transactions of 16 documents (nothing reads the
  index until the mark is cleared, and one transaction holds a lock, a
  copy of the key, for each entry it writes);
- the range entries of all the indexes being built go to one sort
  (`RangeRebuild::push`, from `RangeIndex::rebuild`), and each document's
  summary of them to the same transactions.

The builders share 64 MiB for what they keep in memory before they write
(`BUILD_MEMORY`, in equal shares, at least 8 MiB each); a sort that
outgrows its share writes run files (`~sort-build-N`, `~sort-ranges-N`,
not those of other sorts, which may run in transactions meanwhile). One
such build runs at a time; a second one fails as busy.
After the last document, the full-text builds write their last records
and commit, a checkpoint writes the pages those transactions changed,
`RangeRebuild::finish` writes the sorted range entries in place, page by
page and unlogged, copying the other range indexes' entries and swapping
the new tree in under the old root, and the value index is swapped in the
same way last. Only then are the marks cleared, so a crash anywhere in
between leaves them, and the next open does the whole pass again.

The value index swap holds transactions off, but the pass before it
commits transactions of its own, so it cannot hold them off from its
start. Instead a build that fills full-text or range indexes starts only
when nothing else uses the database (`Database::check_idle`: no
transaction, no rebuild or backup, no snapshot in use), and once
transactions are held off for the value index swap, it reads the list of
collections, documents and indexes again and compares it with what it
built from. If a document was stored, replaced or deleted in a collection
it built, or one of that collection's indexes was created or dropped, the
build fails with `TxnError::Busy`, the marks stay, and the next build
starts over; nothing was read from the indexes meanwhile. Documents
stored in other collections during the pass keep their value entries: the
swap keeps the entries of every document those collections hold when
transactions are held off. A build that fills only the value index
commits nothing and holds transactions off from its start, as before. A
database thread runs one job at a time, so on a server nothing is stored
in between.

The engine and the client use this for imports of 16 MB of XML or more
(`Bulk::Auto`, `BULK_IMPORT_BYTES`): the import defers each collection it
creates or fills, stores the documents and builds the indexes before it
compacts. A database thread that has had no job for five minutes
(`worker::BUILD_IDLE`) builds what an import cut short left deferred.
Clients reach both steps through the `DeferValueIndex` and
`BuildValueIndexes` requests of the protocol. The build rewrites the
whole value index, keeping the other collections' entries, while every
transaction waits, so its cost follows the database's size rather than
the deferred collection's: `BuildValueIndexes` and
`Session::build_value_indexes` need `manage` on the database, as
compaction does, and `DeferValueIndex` only `write` on the collection.

**Rebuilding** (decision `bulk-import`). `ValueIndex::rebuild(memory)`
starts building the whole index again and returns a `ValueRebuild`; no
transaction can start until it ends. The caller reads each document from
`ValueRebuild::snapshot()` and hands it to `add`, which computes the
document's entries and sorts them (the catalog's build computes them in
its own pass and hands them to `push`; with `rebuild_later` transactions
are held off only from `hold` on, see above): entries collect in memory until they
hold `memory` bytes (`REBUILD_MEMORY`, 64 MiB, for the catalog), then are
sorted and written to a run file `~sort-run-N` in the database directory.
The rebuild uses several threads (decision `parallel-builds`): the
catalog hands each document as stored (`BuildDoc::Encoded`, from
`NodeStore::read_encoded`, with the name table), helper threads decode
it, find its nodes' paths with `PathIndex::table()` and compute its
entries, and the entries go to the sort in document order, 16 documents
after the document was added, also on one thread
(`ValueRebuild::threads`). Each buffer of entries is sorted on several
threads, its slices merged after, with equal keys in the order they came.
The disk sees the same operations whatever the number of threads.
`finish` merges the runs in key order and writes the entries page by page
into a new tree that replaces the old one in one logged step
(`VTree::rebuild`, `docs/storage/mvcc.md`); `finish_keeping(keep)` also
keeps the current entries of every document `keep` accepts, such as
those of collections that were not rebuilt. Run files are removed at the
end, and a sort removes those a crash left before it starts. Building the
index of the 100 MB dictionary corpus this way takes 14.5 s, against 33 s
for `add` in one transaction; 3.8 s of it reads the documents and about
6 s computes the entries, which both ways pay.

**API.** `ValueIndex::eq(snapshot, paths, value, form, doc)` and
`starts_with(snapshot, paths, prefix, form, doc)` return `ValueHit`s
(posting plus `certain`), where `form` is `KeyForm::Exact` or
`KeyForm::Folded`; `find_eq(snapshot, path_index, steps, value, form, doc)`
first matches the steps against the path summary.
`starts_with_until(…, f, past)` hands each hit to `f` as
`starts_with_each` does, but reads each path's value entries in batches
(64 entries, doubling up to 4,096) and asks `past(key, fixed)` after each
with the folded key of the last entry and the length of the folded
prefix. Once `past` says yes, it reads only the entries that leave that
key, after the prefix, for a byte `FoldedBound::orders` does not order
(anything but space, `-`, `.`, digits and `a`–`z`), plus the values filed
apart and the wrapper markers, which it reads in full anyway.

**Tests.** `crates/urdr-catalog/tests/path_index.rs` also checks, after
each random step and for every snapshot, that `eq` for every path and value
equals a full scan of the stored documents, and that exact prefix search,
folded `eq` (in lower and upper case) and folded prefix searches equal the
scan grouped by folded value, each node once. Uncertain hits are re-checked
in the document the way a caller would, and the test fails if one is not a
wrapper or a value longer than a key, or if a wrapper is reported as
certain; the random documents put whitespace between children for some
elements so that wrappers occur. `urdr-collation/tests/fold.rs` checks that
`fold_prefix` gives a prefix of the folded whole for any Unicode string.
The fold's unit tests check its per-character keys for Latin text (the
quick path that skips ICU4X for Latin-1, Latin Extended and General
Punctuation) against the full rules, character by character, in pairs and
in random strings. The value index's unit tests check that the one pass
over a document's records gives every node the entry it would get by
finding it and reading its string value, on the fixtures and on random
trees. `catalog.rs` finds the Haller headword
`všemír` exactly and as `VSEMIR`, checks the per-collection opt-out, and
checks the rebuild when the fold version is missing. `path_index.rs` then
rebuilds the value index from half of the documents, keeping the entries
of the others, and from all of them, sorting through run files, and checks
it against the scan again. `catalog.rs` crashes at a random moment of the
build at open, twice per seed with injected faults, both for an index of an
older version and for one a bulk import deferred and left with replaced
documents, and checks that the next open finds the index current, used
and complete. It also defers one of three collections, stores, replaces,
deletes and aborts documents in it, checks that none of that writes value
entries and that the build waits for a running transaction, then checks
that the built index finds the documents a transaction would have
indexed, with the other collections' entries kept. The sort's unit tests check
key order from memory and from runs, the removal of runs an unfinished
sort left, the refusal of records over 64 KiB, and that any number of
threads gives the same records in the same order. The value index's unit
tests check that a rebuild on 1, 2, 4 and 8 threads makes the same disk
operations (the simulator's trace) and finds the same nodes, and that a
path table finds the paths the index finds, on another thread, and
reports a path it does not know. The pipeline's unit tests check that
results come back in order a window later and that a job that panics
fails without stopping the others.

`crates/urdr-catalog/tests/build.rs` checks the one pass that builds
what a bulk import deferred. With three collections, one left alone, one
filled as by a bulk import and one with only its value index deferred,
one build gives full-text hits, range entries and value hits equal to
those of a database that kept every index in each transaction, and on 1,
2 and 4 threads it makes the same disk operations and stores the same
bytes in every index tree. A crash suite crashes at a random moment of
the build at open, twice per seed with injected faults, and requires
that the next open leaves nothing deferred and every index complete. A
document stored in the built collection while the build runs makes it
fail as busy with the marks left, and the next build equals the database
that kept its indexes; a document stored meanwhile in another collection
keeps its entries and the build finishes. A build that would commit
refuses to start while a snapshot or a transaction is open, before it
clears anything, and a build of the value index alone still runs beside
a reader of the newest commit.

**A document in batches.** For a document stored a batch of records at
a time, `ValueIndex::entries` collects the same entries as `add`: each
node's entry goes to the external sorter (`~sort-values-N` run files),
keyed by its head and label, and the sorted entries are grouped into
lists as for a whole document. Element values are cut from the
document's text, which stays in memory up to 32 MB and moves to the file
`~text-values` beyond that; an element's whole value is read back only
when it is not a wrapper. An element with direct text over a large part
of the document (a root with text of its own) still has its whole value
in memory once, when it closes.

## Documents over 16 MB

`Catalog::store_xml` stores a document of more than `STREAM_MIN_BYTES`
(16 MiB; `Catalog::set_stream_min_bytes` changes it) a batch of records
at a time, with its path and value entries collected as above, so its
size does not set the memory the store takes. Its full-text and range
entries are not made in the same transaction: the store writes a
pending mark (`P`, collection, document) in the catalog's meta tree, and
the collection reports `indexes_deferred` until they are there, so
searches and range comparisons take the slower route meanwhile and stay
correct. After each job, while no transaction is open, the database's
thread calls `Catalog::index_pending`, which adds each waiting
document's full-text and range entries in a transaction of its own and
deletes its mark.

Neither step reads the document whole:

- **Full-text entries** (`FullTextIndex::parts`, `FullTextParts`). The
  document's units come from the path index (`PathIndex::lookup` for the
  paths the unit steps match), in document order. They are read
  4,096 at a time with `NodeStore::read_partial_at`, which reads each
  unit's subtree and its ancestors with their attributes, so a unit's
  text and inherited `xml:lang` are the same as in the whole document.
  The pieces of the postings records (term, unit, positions) go through
  an external sorter (`~sort-fulltext-N`) and are packed into records in
  term and unit order at the end, byte for byte the records
  `FullTextIndex::add` writes for the whole document.
- **Range entries** (`RangeIndex::add_parts`, `RangeParts`). For an index
  whose key expressions read only the target's subtree, the target's
  nodes are read 4,096 at a time in the same way, and the count and
  checksum of `idx.range.docs` are summed over the parts. Whether a key
  reads only its subtree is `KeyEvaluator::reads_subtree_only`: the
  engine's evaluator says yes when every step of the compiled key goes
  down (child, descendant, attribute, self) and every function it calls
  only works on the values it is given (`string`, `lower-case`,
  `normalize-space`, casts, arithmetic and the like); `/`, `//`, other
  axes, `root()`, `doc()`, `id()` and variables say no. An index with
  such a key reads the document whole, once for all of them.

Replacing or deleting a big document removes its entries the same way:
the full-text and range entries by the parts above, then the path and
value entries from its records read 1,024 chunks at a time
(`NodeStore::open_cursor`, `PathEntries::remove`,
`ValueEntries::remove_from`), and its chunks are deleted by the keys
its directory gives, without reading them. A range removal checks the
summed count and checksum against the recorded one at the end and, if
they differ, deletes the document's remaining entries by reading the
whole index, as for a whole document. A document still waiting for its
full-text and range entries has none to remove; its mark goes with it.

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

The entry value is three bytes: a flag (bit 0: a string field was cut)
and the length of the label at the end of the key, as a little-endian
`u16`, so a reader can split the key into its parts.

**Removing a document's entries** (decision `range-index-removal`). The index keeps no second
copy of each entry. A side tree `idx.range.docs` holds one record per index
and document (index ID, document ID): how many entries the document added
and a checksum of their keys (the sum of each key's FNV-1a hash, so the
order does not matter). When the document is replaced or deleted,
`RangeIndex::remove` computes its entries again from the stored document
and deletes them if the count and checksum match. If they do not, because
a key expression answers differently now (one that reads the clock, say)
or fails, it reads the whole index and deletes every entry of that
document instead, which is slow but leaves nothing behind.

`idx.range.meta` records `SORT_KEY_VERSION` and the entry layout version
(2); when the catalog opens a database built with another version of
either, it rebuilds every declared index.

**In the engine.** `Session::create_index` and `drop_index` declare and drop
an index (`urdr:INDX0001` for an invalid target or key expression, or a
key expression that fails on a stored node). The engine sets its
`XQueryKeys` evaluator when it opens a catalog, so keys are any expression
the XQuery evaluator supports. How queries use the index is in
[`docs/query/evaluation.md`](../query/evaluation.md#range-indexes).

A key is a query, and it is not evaluated on the thread of the request:
the database's own thread computes the keys of a document as it stores
it, and the helper threads of a build (`pipeline.rs`) compute those of
the documents already stored. Both kinds of thread have a 16 MiB stack
(`DATABASE_THREAD_STACK` in the engine's `worker.rs`,
`pipeline::HELPER_STACK`) and say so to the evaluator, the database's
thread where it starts and a helper where its key evaluator is made
(`pipeline::helper_stack`). So a key whose function calls itself without
end stops with `urdr:INDX0001` (the message says that function calls are
nested too deeply), and the document or the index is refused. With the
2 MiB of a default thread and nothing said, such a key overflowed the
stack at 199 levels in a release build, which aborts the process
(`crates/urdr-engine/tests/runaway_keys.rs`).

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
and the store, and that dropping the index removes its entries. A third
uses an evaluator whose answers change between store and delete, and
checks that the document's entries still go. Unit tests
check that number and date keys sort like their values.

## Checking the indexes (U-09)

`Catalog::check_indexes` compares every index with the documents (decision
`index-check`). For each document and index it adds up the entries the
document should have and those stored, each entry as a 64-bit hash, in a
`check::Tally`: a count and a sum, so the order in which entries come does
not matter, and a document's entries may lie anywhere in the index. The
entries of a list count one by one (`path_tally`, `DocValues::tally`,
`RangeEntries::tally`, and `DocWords::tally` for full text), so it does not
matter where a list was cut. `PathIndex::stored`, `ValueIndex::stored`,
`RangeIndex::stored` and `stored_summaries`, and `FullTextIndex::stored`
read the records in key order, some at a time.

It comes in two halves, because a server's database thread must not be held
up. `Catalog::begin_index_check` takes a snapshot and gives an `IndexCheck`,
which stays with the database and reads a piece at a time
(`Catalog::check_next`), and an `IndexChecker`, which needs no storage: it
decodes the documents, works out their entries on helper threads, and
compares. In the engine the database's thread reads and the thread of the
request compares (`urdr-engine`'s `check.rs`).

Entries that are missing or left over on purpose are not compared: those of
collections whose indexes wait to be built, and the full-text and range
entries of a document of more than 16 MB that were not added yet.

## Still to come

- Online builds for existing collections, and `EXPLAIN` showing an index
  for every dictionary query.
