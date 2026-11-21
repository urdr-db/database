# Entry size limit

Taken on 21 Nov 2026 by the maintainer, after storing a TEI edition
failed with "record of 1048 bytes exceeds the limit of 987"
(`urdr:STOR0001`): a value index list had been closed by its own length
only, so a few long values that started the same, with its key, passed
the limit.

One entry of a B+tree page, key and value together, stays limited to
about 1 KB (987 bytes in a versioned tree: `VTree::max_value`), so that
a page of 8 KB holds at least eight entries. Storage does not take
larger entries. Whatever stores data cuts it into entries that fit: the
node store cuts documents into parts of 960 bytes, and every index cuts
its lists and records before an entry would pass the limit, counting the
key and the next item it adds (`path::fits` in the path and value
indexes, `VTree::max_value` in the full-text index). A new index or
record must do the same and have a test that it does. What still goes
into a key whole is refused with `urdr:STOR0001`, never stored damaged:
a document or element name of about 950 bytes, or a node nested so deep
that its label nearly fills an entry: about 120 to 400 levels, depending
on how many siblings each level has, where TEI editions use about 10 to
40.

Chosen over overflow pages, which would put the rest of a large entry
on extra pages: that changes the page format, the WAL, recovery and
versioning, would need existing databases converted, costs extra reads
for large entries, and would not help long keys, which must stay short
to be compared and searched.
