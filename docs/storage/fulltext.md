# Full-text index layout (`urdr-fulltext`, FT-02)

The full-text indexes of a database share four versioned B+trees
(decision 66). Every key starts with the index ID (8 bytes, big-endian),
so one index's entries are one key range. What the index does is
described in [`docs/query/full-text.md`](../query/full-text.md).

## `ft.post`: postings

One record holds, for one term in one document, a run of units in
document order with their word positions. Units are named by their
number in the document: their place in document order among the
document's units, as `ft.units` lists them. A number takes a byte or two
where a label takes six or more, and most records hold only a piece or
two.

- **Key:** index ID as its length (1 byte) and its significant big-endian
  bytes · term, UTF-8, with `0x00` escaped as `0x00 0xFF` and ended by
  `0x00 0x00` · document ID, written like the index ID. That is the whole
  key of a term's first record in a document, which is most of them. A
  further record adds the number of its first unit and its first position
  (both written like the IDs), which keep it unique and in order.
- **Value:** pieces, each the unit number (in a record's first piece) or
  the gap from the previous piece's unit number (varint), the number of
  positions (varint), and the positions as gaps from the previous one
  (varints, the first from 0). A piece holds at most 64 positions; a unit
  with more takes several pieces, perhaps in several records.

A record grows to about 640 bytes, and never past what a B+tree entry
holds for its key. Escaping keeps term order and lets a prefix search read
one key range. Terms are cut to 100 bytes on a character boundary. Keys
are kept short because most records are small: in the dictionary
benchmark four records in five hold under 16 bytes, so the key and the
page slot are most of a record's size.

## `ft.units`: unit lengths

- **Key:** index ID (8, big-endian) · document ID (8, big-endian); a
  further record of the same document adds its first unit's label.
- **Value:** pieces, each a unit label written against the previous one
  (shared prefix length and remaining length as varints, then the rest;
  the first of a record in full) and the unit's number of words (varint),
  up to about 640 bytes. The units' order here gives their numbers.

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

A document's entries are computed again from the document and their keys
deleted; reading text gives the same terms for one definition and one set
of versions, and any version change rebuilds the index first. The
`ft.stats` record says whether the document was indexed at all.
