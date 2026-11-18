# Node store (`urdr-nodestore`, P1-11 and P1-12)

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

## Documents as chunks (P1-12, decision 25)

A document is a sequence of records in document order. Each XDM node is a
labeled record. Markup XDM does not model but that must come back as
stored (invariant 21) is kept too: the XML declaration, the document type
declaration, entity references, CDATA sections and whitespace outside the
root element. Inside a text node it is kept as segments (`Ha&eacute;ller`
is one text node whose segments remember the reference); elsewhere it is a
marker record with its element depth. Reading a document gives back the
exact parser events it was stored from.

The records are cut into chunks of about 16 KiB, always after a labeled
record. A B+tree entry holds about 1 KB, so a chunk is stored as parts of
at most 960 bytes (Martin's choice over a new chunk page type).

| Tree | Key | Value |
| --- | --- | --- |
| `nodes.dir` | document ID + label of the chunk's last labeled record (`0xFF` for the last chunk) | chunk ID, part count, size |
| `nodes.chunks` | document ID + chunk ID + part number | part bytes |
| `nodes.names` (not versioned) | name, or name ID | name ID, or name |

Both chunk trees are versioned (`urdr-txn`), so storing, replacing and
deleting a document is transactional. The chunk holding a label is the
first directory entry at or after it. Labels are stored relative to the
previous label in the chunk (shared prefix length plus the rest).

## Reading for queries

`NodeStore::open_tree(snapshot, doc)` loads every chunk of the document and
returns a `StoredDocument`, which implements `urdr_xdm::TreeSource` with
plain in-memory navigation. Martin chose to keep `TreeSource` navigation
synchronous with this async open step; queries run on the storage thread,
so the `Send + Sync` bounds may be dropped later if chunks are loaded
lazily during navigation.

## Not yet (when P1-12 widens)

- Careting for inserts between siblings, and edits that rewrite, split and
  merge chunks.
- The XML conformance suite round trip, the comparison with P1-01's
  in-memory tree, the concurrent simulation suite, and the 1 GB bulk-load
  benchmark.
