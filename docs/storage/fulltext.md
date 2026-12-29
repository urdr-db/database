# Full-text index layout (`urdr-fulltext`, FT-02)

The full-text indexes of a database share five versioned B+trees
(decision 66). Every key starts with the index ID (8 bytes, big-endian),
so one index's entries are one key range. What the index does is
described in [`docs/query/full-text.md`](../query/full-text.md).

## `ft.post`: postings

One record holds, for one term in one document, a run of units in
document order with their word positions. Units are named by their
number in the document, which `ft.units` lists. A number takes a byte or
two where a label takes six or more, and most records hold only a piece
or two.

- **Key:** index ID as its length (1 byte) and its significant big-endian
  bytes · term, UTF-8, with `0x00` escaped as `0x00 0xFF` and ended by
  `0x00 0x00` · document ID, written like the index ID. That is the whole
  key of a term's first record in a document, which is most of them. A
  further record adds the number of its first unit (below) and its first
  position (written like the IDs), which keep it unique and in order.
- **Value:** pieces, each the unit number written against the previous
  piece's (against 0 in a record's first piece; below), the unit's
  number of words (varint), the number of positions (varint), and the
  positions as gaps from the previous one (varints, the first from 0). A
  piece holds at most 64 positions; a unit with more takes several
  pieces, perhaps in several records, each with the unit's number of
  words.

The number of words is what ranking needs of a unit (decision
`fulltext-unit-lengths`): with it beside every posting, a search ranks
its hits from the postings alone and reads `ft.units` only for the
labels of the hits it keeps.

A record grows to about 640 bytes, and never past what a B+tree entry
holds for its key. Escaping keeps term order and lets a prefix search read
one key range. Terms are cut to 100 bytes on a character boundary. Keys
are kept short because most records are small: in the dictionary
benchmark four records in five hold under 16 bytes, so the key and the
page slot are most of a record's size.

### Unit numbers

A unit keeps its number for as long as it is there (U-11, decision
`unit-numbers`), so putting in or taking out others leaves its postings
alone. Numbers grow in document order. A number has a main part and a
part between, 32 bits each. A document indexed whole has units 1, 2, 3 …
with part between 0; a unit put in later between two neighbours gets a
number between theirs, with a part between unless whole numbers are free
there (`number::assign`).

- **In a value,** a number is written against the one before it: 0 for
  the same number, `n + 1` for a main part `n` higher and part between 0
  (varint), else 1, how much higher the main part is, and the part
  between (varints). So a number without a part between takes the bytes
  the gap alone would.
- **In a key,** the main part is written like the IDs, followed, when
  there is one, by the byte `0x10` and the part between, written likewise.
  That byte is larger than any length byte, so keys sort as the numbers.

### Edits

For an edit of a document (`FullTextIndex::edit`), the units it may
change are those among the nodes around its changes, and for a changed
`xml:lang` those inside that element. Their words are read in both
versions, and for each term whose postings differ the records that hold
or would hold those units are read and written again. A record that grows
past an eighth more than its size is cut in pieces of even size; one
under a quarter takes in the next one. A term's postings of one document
are either all own records or all packed, and an edit leaves them where
they are. The units records change in the same way, and `ft.stats` by the
difference. When there is no number left between two units
(`can_edit` says so before anything is written), the document's entries
are removed and added again.

## `ft.shared`: packed postings

Records of the postings tree are per document, so storing two documents
never writes the same record, but most are tiny. Before compaction the
catalog packs every term's postings, of all documents, into shared
records (`Catalog::pack_fulltext`, decision `fulltext-shared-records`);
the server runs it before every compaction.

- **Key:** index ID and term as in `ft.post` · then the document, unit
  and position of the *last* position in the record (each written as in
  `ft.post`). The record holding a document is therefore the first whose
  key is at or after that document.
- **Value:** groups, one per document: the document (its ID in the
  record's first group, the gap from the previous group's after), the
  number of pieces (varint), and the pieces as in `ft.post` (unit number,
  the unit's number of words, number of positions, position gaps). A document whose postings do not fit continues in the next
  record.

An index built over documents already stored (one declared on a
collection that holds documents, or rebuilt after a version change)
skips the postings tree: `FullTextIndex::build` reads the documents in
ID order, keeps each term's postings in memory as varints, and writes
them straight into shared records, terms in key order, when they take
`BUILD_MEMORY` (64 MiB) or the build ends. The postings of the 100 MB
dictionary benchmark take about 27 MB, so they are written in one batch.
A term written in several batches gets records of each, and since each
batch holds later documents than the one before, the records still hold
increasing documents, as packing leaves them. Documents stored later get
records of their own again.

The build uses several threads (decision `parallel-builds`). The
database's thread reads each document as stored
(`NodeStore::read_encoded`); helper threads decode it, find its units
through a copy of the path summary (`PathIndex::table`), read the units'
text, cut it into words and group them by term;
the database's thread then writes each document's unit and stats
records and merges its terms into the kept postings, in ID order, 16
documents after reading it, waiting for its helper if need be. It does
so on one thread too, so the database sees the same reads and writes in
the same order whatever the number of threads, and the index is the
same.

The build of the indexes a bulk import deferred reads each document once
for all of the collection's indexes (`docs/storage/indexes.md`): a
`FullTextReader` finds one document's words on the helper thread that
decoded it, and `FullTextBuild::add_words` takes them on the database's
thread, as above.

Searches read both trees for a term. Packing replaces a term's records
in both trees by new shared records, in batches of terms per
transaction. Removing a document deletes its own records; for a term
of which it has none, the document was packed, and the shared records
holding it are rewritten without it.

## `ft.units`: unit labels, numbers and lengths

- **Key:** index ID (8, big-endian) · document ID (8, big-endian); a
  further record of the same document adds its first unit's label.
- **Value:** pieces, each a unit label written against the previous one
  (shared prefix length and remaining length as varints, then the rest;
  the first of a record in full) and twice the unit's number of words
  (varint), plus one when the unit's number follows, up to about 640
  bytes. Without it, the number is the next main part after the previous
  unit's, and 1 at the start of a record. A search reads these records
  only for the labels of the hits it returns.

## `ft.stats`: document totals

- **Key:** index ID (8) · document ID (8, big-endian).
- **Value:** the document's number of units (u32, little-endian) and of
  words (u64, little-endian).

Ranking needs the number of units and the average unit length; they are
the sums of these records. Keeping them per document means two
transactions storing different documents never write the same record, so
neither has to wait for or fail against the other.

## `ft.meta`

One record, `version`: `FOLD_VERSION`, `ANALYZER_VERSION` and the layout
version (u32 each, little-endian). The catalog rebuilds every full-text
index when it differs.

## Removing a document

A document's terms are found by reading its text again, which gives the
same terms for one definition and one set of versions; any version change
rebuilds the index first. For each term, the records whose keys start
with the term and document are deleted, and so are the document's units
records: where records begin depends on the document's edits. The
`ft.stats` record says whether the document was indexed at all. Packed
postings are taken out of their shared records as described above.

## A document in parts

A document over 16 MB is indexed, and its entries removed, a part at a
time (`FullTextIndex::parts`): its units are read in batches with their
subtrees and ancestors (`NodeStore::read_partial_at`), units keep their
numbers across batches, and each piece of a postings record (term,
document, unit number, piece number; its first position and body) goes
to an external sorter. At the end the pieces come back in term and unit
order and are packed into records by the same rules as above, so the
keys and values are exactly those of the whole document. Units records
are made as the units are read and `ft.stats` counts them all. See
[the index storage notes](indexes.md#documents-over-16-mb).
