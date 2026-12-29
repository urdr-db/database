# Node store (`urdr-nodestore`, P1-11, P1-12 and U-03)

## ORDPATH labels (P1-11)

Every node has a label for its whole life (invariant 6): the path of
ordinals from the document node down. The document node is the empty
label; its children are `1`, `3`, `5`, and so on; an element's attributes
take the first ordinals of its child list, then its children follow.
Ordinals given at load time are odd; the even numbers are kept free for
inserting between siblings later (careting).

Each ordinal is written as a self-delimiting, byte-aligned code whose byte
order is numeric order (Martin's choice over the bit-packed codes of the
ORDPATH paper). -64 to 63 take one byte; larger values take a tag byte
saying how many bytes follow. So comparing two labels byte by byte gives
document order, and a parent's label is a prefix of its children's. The
table is in `crates/urdr-nodestore/src/ordpath.rs`.

### Carets and stamps (U-03)

A label is a list of *steps*, one per level. A step is zero or more even
ordinals (carets) closed by one odd ordinal; a load-time step is a single
odd ordinal. A node inserted between siblings `1.1` and `1.3` gets the step
`2.7`, so its label is `1.2.7`: the caret `2` sorts between the
neighbours, and the odd `7` closes the step, so the node is one level below
`1`, not two. Its parent is `1`, its depth 2, and its own children are
`1.2.7.1`, `1.2.7.3`, and so on. Repeated inserts at the same place go
deeper in carets (`1.2.2.9`, ...) without renaming anyone.

The odd ordinal that closes an inserted step is `2 * stamp + 1`, where the
stamp is the number of the document version that made it. So no version ever
makes a label an earlier version used, even for a node deleted since: two
inserted steps with the same carets differ in their stamp, and an inserted
step always has a caret, which a load-time step never has (Martin's choice
over keeping a list of deleted labels, or allowing reuse).

## Documents as chunks (P1-12, decision 25)

A document is a sequence of records in document order. Each XDM node is a
labeled record. Markup XDM does not model but that must come back as
stored (invariant 21) is kept too: the XML declaration, the document type
declaration, entity references, CDATA sections and whitespace outside the
root element. Inside a text node it is kept as segments (`Ha&eacute;ller`
is one text node whose segments remember the reference); elsewhere it is a
marker record with its element depth. Reading a document gives back the
exact parser events it was stored from.

Storing a document builds its records straight from the parser, one
piece at a time, as a handler of `Parser::read` over the bytes in memory:
names and text are looked at where the parser has them, borrowed, and
copied only into the records that keep them, so the parser's events are
never made, let alone all kept in memory (`ParsedDocument::parse`,
`StreamParser`). Building the records of the 100 MB XMark document this
way runs at about 105 MB/s, against 61 MB/s through owned events. Each
label is built in place from its parent's, without a temporary buffer,
and the pieces of a text node are joined in one reused buffer, so its
characters take a single allocation of their exact size. The parser is
now a little under half of that time; most of the rest is allocating
each record's strings and freeing them. Storing the whole document
(`urdr-storebench`, no extra indexes) takes about 9.5 s, against 11.1 s
before; most of that is now the database writes and the automatic
path-value index, not parsing. That needs no database, so the server parses on the caller's thread and frees
the document's text before handing the records to the database's thread;
names get their dictionary IDs there (`NodeStore::store_parsed_doc`). The
records of the whole document stay in memory until it is stored, because
the indexes are filled from them. In memory a record is kept small: a
text node holds one segment of 32 bytes, the rare XML and document type
declarations are boxed, and the stored document's entry for each node,
with its links to the nodes around it, takes 32 bytes. Storing a 94 MB XMark document peaks at about
1.4 GB with a 1 GiB page cache, down from 3.3 GB when all of the events
were kept (`urdr-storebench`).

A large document can instead be stored a batch of records at a time:
`StreamParser` hands out the records of the next few thousand nodes, and
`NodeStore::write_doc` gives a `DocWriter` that interns each batch's new
names, writes each chunk as it fills and hands the records back for the
indexes. The chunks are byte for byte the ones a whole-document store
writes: a full chunk waits for the next record, since the last chunk's
directory key is different.

The records are cut into chunks of about 4 KiB, always after a labeled
record. A lookup that returns one node must decompress its chunk and read
it from the start up to that node, so the chunk size sets the cost of
every index lookup: 4 KiB chunks made the dictionary benchmark's prefix
lookups about 40% faster than 16 KiB ones, for about 3% more space on
disk and 0–5% slower reads of whole documents (decision `chunk-size`).
The size is used only when writing: documents stored with another size
read as before. A B+tree entry holds about 1 KB, so a chunk is stored as
parts of at most 960 bytes (Martin's choice over a new chunk page type).

| Tree | Key | Value |
| --- | --- | --- |
| `nodes.dir` | document ID + label of the chunk's last labeled record (`0xFF` for the last chunk) | chunk ID, part count, stored size, and the size before compression for a compressed chunk |
| `nodes.chunks` | document ID + chunk ID + part number | part bytes |
| `nodes.names` (not versioned) | name, or name ID | name ID, or name |

**Compression** (decision `chunk-compression`). A chunk is compressed as
one LZ4 block (the `lz4_flex` crate, safe Rust) before it is cut into
parts, when that makes it smaller; its directory entry then also holds the size before
compression, and reading decompresses it. Dictionary text squeezes to
less than half: in the 10 MB dictionary benchmark documents went from
1.23 to 0.57 times the XML size, and lookups that read documents got
slightly faster, since fewer pages are read. Chunks that would not shrink
are stored as they are, and their entries keep the old form, so both
kinds can sit side by side.

Both chunk trees are versioned (`urdr-txn`), so storing, replacing and
deleting a document is transactional. The chunk holding a label is the
first directory entry at or after it. Labels are stored relative to the
previous label in the chunk (shared prefix length plus the rest).

## Reading for queries

`NodeStore::open_tree(snapshot, doc)` loads every chunk of the document and
returns a `StoredDocument`, which implements `urdr_xdm::TreeSource` with
plain in-memory navigation.

A document read from the store is not turned into a record per node
(decision `lazy-records`). It keeps the bytes of its chunks,
decompressed, and one pass over them checks every record and notes, for
each node, 32 bytes: where the record's body starts, its kind, which of
the document's names it has, and its parent, first child, next sibling,
first attribute and next attribute. The node's label is kept beside it.
A name is looked up in a short list of the names the document uses; a
text, an attribute value or a namespace declaration is read from the
bytes when it is asked for. `StoredDocument::records()` builds the list
of records the first time it is called and keeps it, for the callers
that want records: index maintenance, updates and `events()`. A document
that was just stored already has its records and keeps them.

`StoredDocument::again()` gives the same document as a tree of its own:
another tree identity, later than every tree made before, over the same
bytes and node list, which the two share. Nothing is read or copied. The
engine uses it for documents it keeps between requests (decision
`document-cache`), so that each request has nodes of its own, in the
order it asked for its documents.

The nodes are in document order, an element's attributes just after it,
so the descendants of a node are the nodes from the one after it up to
its next sibling, or to the next sibling of its nearest ancestor that
has one, or to the end. `TreeSource::next_below` reads through that
range for the next node of a kind or a name (`scans` is true), as the
parsed tree does ([evaluation](../query/evaluation.md)), instead of
going from link to link; the `descendant` axes of a query or a
stylesheet use it. A name is compared as the document's short list of
names holds it, a processing instruction's target is read from its
record. A document read in part (below) holds fewer nodes in the same
order and is scanned the same way. `tests/scan.rs` compares the scan
with the walk from link to link for every node, kind, name and limit of
whole documents and of documents read in part.

The pass refuses what building the records refused: a record cut off, an
unknown kind of record or segment, a string that is not UTF-8, a label
that is not a list of ordinal codes or does not come after the one
before it, a node whose parent is not an open element, a name that is
not in the dictionary. A chunk writes each label as the bytes it shares
with the label before and the rest, so the pass mostly knows a label's
order and its parent from those two numbers, without comparing labels.
Nothing in the crate is `unsafe`, so a string read from the bytes is
checked to be UTF-8 again each time it is read; that check is what
reading a text costs. Martin chose to keep `TreeSource` navigation
synchronous with this async open step; queries run on the storage thread,
so the `Send + Sync` bounds may be dropped later if chunks are loaded
lazily during navigation.

## Partial reads (decision 61)

A lookup through an index usually needs one entry of a large document,
not all of it: the dictionary's files hold 17 entries (about 170 KB), and
decoding a whole one costs about 4 ms. `NodeStore::read_partial(snapshot,
doc, targets)` reads only what the nodes labeled `targets` need:

- each target's subtree, with the markers inside it;
- each ancestor of a target, with the ancestor's attributes.

Only the chunks holding those are read. The chunk directory is keyed by
each chunk's last label, so the target's chunk is the first entry at or
after its label, and the subtree ends in the chunk holding the label
`target + 0xFF`, which sorts after every descendant. An ancestor's
attributes follow it and may run on into the next chunk; reading goes on
while a chunk ends inside them.

Inside a chunk, a record no target needs is stepped over without being
built, and decoding stops once nothing after it in the chunk is needed.
Labels are in document order and an element's attributes come before its
children, so after a skipped record the next needed one can only be the
next target's first ancestor (or the target itself) that comes after the
skipped record, or something later. When that label is past the chunk's
last label, the rest of the chunk is not decoded. Prefix lookups at
100 MB, which read about 50 hits from about 45 documents, spend about a
fifth less time.

The result is a `StoredDocument` with `is_partial()` set. Navigating from
a target down, or up its ancestors, gives the same nodes, names, values
and namespaces as the full document; ancestors' siblings and everything
outside the targets are missing, so an ancestor's string value and the
sibling and following axes would be wrong. Martin chose this over
loading chunks during navigation (which would make every `TreeSource`
call able to wait for the disk) and over caching decoded documents
(slow first reads, several GB of memory for the 1 GB dictionary). The
query planner may use a partial read only when the rest of the query
stays inside the found nodes, for example returning or serializing them;
otherwise it reads the whole document.

`NodeStore::read_partial_encoded` does the first half only: it reads the
chunks the targets need, as stored, into an `EncodedPartial`, and
`EncodedPartial::decode(names)` decompresses them and picks the records
out on whatever thread it is called on, giving the same document. The
engine reads for queries this way (decision `caller-thread-decode`).
Which chunks are needed is known from the chunk directory alone, with one
exception: whether an ancestor's attributes run on into the next chunk.
That is asked only when a chunk's last label is a child of the ancestor,
and answered by stepping over the chunk's records without building any.

**For an edit** (U-10, decision `edit-reads`) `NodeStore::read_around(
snapshot, doc, targets)` reads more: the target's neighbours, up to and
with the next element on each side, of which only its own record. The node
after a target follows its subtree. The one before is found from the
record in front of the target: that record is the neighbour or lies inside
it, so its label names the neighbour, whose record is then read from its
own chunk. An attribute stands for its element. Markers are left out: they
stay as stored in front of nodes that do not change. The result says which
subtrees it has whole (`StoredDocument::whole_parts`), and
`prepare_version` accepts it as the old version. When more than a quarter
of the chunks would be read, or a target is the document element, there is
no result and the caller reads the document whole.

## Decoding on other threads (decisions `parallel-builds`, `caller-thread-decode`)

Index builds read every document of a collection, and decompressing and
decoding the chunks is most of that work. It needs no storage, so a build
may do it on helper threads while the database's thread reads the next
documents. `NodeStore::read_encoded(snapshot, doc)` reads a document's
chunks as they are stored and returns an `EncodedDocument`, which may be
sent to another thread. `EncodedDocument::decode(names)` decompresses and
decodes it into the same `StoredDocument` that `NodeStore::read` gives;
`read` itself fetches and decodes in the same two steps. Queries read
their documents the same way: the database's thread fetches, the thread
running the query decodes.

Decoding needs the element and attribute names by ID. The name
dictionary lives in storage, so `NodeStore::name_table()` reads all of it
into a `NameTable` that helpers share. The table is kept until a name is
added, so asking again, as every query that reads documents does, costs
nothing while the dictionary stays as it is. Names are never removed, and a
name is in the dictionary before any document using it commits, so a
table read after the build's snapshot was taken has every name the
documents it reads use. A document using a name the table lacks fails to
decode with a corruption error rather than getting a wrong name.

## Reading a document a few chunks at a time

A streamed transform (work package X-05) reads a stored document without
holding it whole. `NodeStore::open_cursor(snapshot, doc)` reads the
document's chunk directory into a `ChunkCursor`, and
`NodeStore::read_next(snapshot, cursor, max)` reads the next `max`
chunks as an `EncodedDocument`; `EncodedDocument::into_records` decodes
them. `NodeStore::read_next_bytes` reads chunks up to a number of stored
bytes instead, and `EncodedDocument::append` puts such pieces together
again, so a big document can be fetched in short jobs and decoded whole
(decision `caller-thread-decode`). `RecordEvents` turns the records, in document order, into parser
events: `push` for each record, `finish` at the end. It keeps only the
open elements, so a document of any size is turned into events in the
memory of its deepest path. `StoredDocument::events` is built on it.

`StoredDocument::to_xml` writes a document held whole as XML text. It
walks the stored bytes the same way but hands each name and string to
`urdr_xml_serialize::EventWriter` as it is, without building the records
or the events:
the text is byte for byte what `write_events` makes of `events()`, and
the engine uses it wherever a stored document is returned as text.

Every call must use the snapshot the cursor was opened on: the cursor
holds the chunk keys of that version, and a later snapshot may no longer
see them. The engine keeps the snapshot and the cursor together on the
database's thread between batches (`urdr-engine`, `stored_stream.rs`),
expires a read left idle for ten minutes, and refuses compaction while a
read is open. Reads for queries (`doc_reads.rs`) keep theirs the same
way, expire after five minutes, and make a compaction wait.

## New versions of a document (U-03)

`NodeStore::store_version(txn, old, doc, version, events, kept)` stores an
edited document as version `version` under the ID `doc`. An update query
passes `old`'s own ID, so the document stays where it is (decision
`document-versions`). `version` must be greater than `old`'s; the catalog
keeps it beside the ID, and its numbers only grow. `kept` gives, for each node of the new document in document order (an element,
then its attributes, then its content; the document node not counted), the
label the node had in `old`, or `None` for a new node. Kept nodes keep
their labels; new nodes get careted labels between their kept neighbours,
stamped with `version`; the children of a new node get fresh odd ordinals, as
at load time.

A kept label must be a node of `old` of the same kind, a child of its new
parent's label and after its kept siblings, and a new node cannot hold a
kept one; otherwise the store fails with `BadEvents` and writes nothing.
Everything is written in one transaction, so readers see either version,
never a mix.

**Only what changed is written** (U-08, decision `partial-writes`) when the
new version is stored under `old`'s own ID. `Changes::between` compares the
two versions record by record: a node's records are its own and the markup
in front of it, and it is new, gone, changed or the same. The chunks that
hold a changed node, or would hold a new one, are read, changed and written
again (`edit.rs`):

- chunks written again together are cut into even pieces of about 4 KiB when
  they hold more than 6 KiB;
- one left with less than 2 KiB takes in the chunk after it, or before it at
  the document's end;
- a piece takes over the ID of a chunk it replaces, and a new chunk gets the
  highest ID plus one, so chunk IDs no longer follow document order: the
  directory does.

When more than half of a document's chunks have a change, it is written whole
as if it were new, unless `old` is only a part of it. `store_version`
returns the changes, from which the indexes find the entries to change
(`docs/storage/indexes.md`). It is `prepare_version`, which makes the
version and its changes, and `write_version`, which writes it: the catalog
asks the indexes in between how much of the document they need.

The events of an edited document usually come from a tree, which knows
nothing of entity references, CDATA sections, how attributes were written,
`<a></a>` against `<a/>`, or the XML declaration, document type and
whitespace outside the document element. Where a kept node did not change,
the new version keeps that markup from the old one (invariant 21): a text
node with the same characters keeps its segments, an attribute with the
same value its written form, an element with the same declarations their
order, and an element that had and has no content its tag form. When the
new events have nothing outside the document element, the old top-level
markup comes back: what came before the first node stays first, the rest
stays in front of the node it preceded, or at the end.

## Not yet (when P1-12 widens)

- Attribute types a DTD declares. The parser reports an attribute declared
  `ID`, `IDREF` or `IDREFS`, but its record does not keep the type, so
  after a document is stored only `xml:id` counts as an ID for `fn:id`.

## Tests

- `tests/slice1.rs`, `tests/scan.rs`, `tests/partial.rs` and the tests
  beside them: random documents, damaged records, partial reads and scans.
- `tests/versions.rs`: random edits stored as new versions, and a crash
  suite (U-03).
- `tests/xmlconf.rs`: every document of the W3C XML conformance suite the
  parser accepts (about 1,960) is stored and read back: the same parser
  events, the same text as the serializer writes, and node by node the
  same tree as `parse_tree` builds in memory. An unchanged second version
  must keep every label. `scripts/fetch-xmlconf.sh` fetches
  the suite; without it the test is skipped, as the parser's own
  conformance test is.
- `tests/concurrent.rs`: in the simulator, three writers store, replace,
  edit, delete and roll back documents while readers hold old snapshots
  and garbage collection and checkpoints run beside them, then the machine
  crashes. A reader must always see a whole document, the one its snapshot
  promised.
- The 1 GB bulk load is measured by `urdr-storebench`.
