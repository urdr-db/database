# Stored documents are read in place

Taken on 25 Nov 2026 by the maintainer, after the performance review of
that day (finding R2: decoding a document builds a string and a list for
every node).

Reading a stored document turned every record of its chunks into a
`Record` of its own: a label, and a body with a `String` for each name,
text and attribute value and a `Vec` for each text node's segments.
Most of the time of a read went there, 80 of 97 ns per node, and into
freeing it all again, although a query looks at few of the strings and
writing the document out needs them only as bytes.

Now a document read from the store keeps the bytes of its chunks,
decompressed, and reads them where they are (`urdr-nodestore`,
`doc.rs`):

- One pass over the bytes checks every record and notes, for each node,
  32 bytes: where its body starts, its kind, its name, and its parent,
  first child, next sibling, first attribute and next attribute. The
  label is kept beside it. No string and no list is built.
- A name is one of the names the document uses, found by a number the
  node holds. A text, an attribute value, a comment or a namespace
  declaration is read from the bytes when it is asked for.
  `StoredDocument::to_xml` writes them out from there.
- `StoredDocument::records()` builds the list of records the first time
  it is called and keeps it. Index maintenance, updates and `events()`
  still work on records, and no other crate changes.
- A document that was just stored has its records already. Its nodes are
  read from them, so storing a document holds nothing twice.

The pass refuses everything that building the records refused, with the
same errors: a record that is cut off, an unknown kind, a string that is
not UTF-8, a label that is not well formed or out of order, a node
without its parent, a name that is not in the dictionary. Tests compare
the two ways on generated and on damaged records. The crate still has no
`unsafe` code, so a string is checked to be UTF-8 once more each time it
is read; the on-disk format does not change.

Measured with `urdr-readbench` on the 100 MB dictionary (584 documents of
171 KB, warm cache, 4 cores), before and after:

| Measure | Before | After |
| --- | --- | --- |
| Whole documents per second, 1 client | 326 | 353 |
| Whole documents per second, 4 clients | 1,216 | 1,797 |
| Indexed lookups per second, 1 client | 2,660 | 4,300 |
| Indexed lookups per second, 4 clients | 8,455 | 13,161 |
| One scan of the collection | 3.4 s | 2.3 s |
| One 10.4 MB document fetched whole | 117 ms | 70 ms |

A decoded document takes about 68 bytes per node instead of about 220.
Decoding and freeing a document is about twice as fast (97 ns per node
before, about 45 after). Writing a document out from the bytes costs
about a fifth more than from ready-made strings, which the faster decode
before it more than pays for. One client fetching the small documents
whole gains little, because most of its time is spent handing the read
between its thread and the database's.

Chosen over keeping `Record` and putting all strings of a document into
one buffer (about the same gain, but the record types change, and with
them the four crates that use them), over only trimming the old decoder
(1.2 to 1.4 times faster, most of the cost stays), and over leaving it.

What is left: a whole document that is only fetched is still linked into
a tree before it is written out, which a writer working straight from
the chunks would skip.
