# Shared value index entries

Taken on 20 Nov 2026, for work package P1-14b, as the last step to bring
the database to about three times the size of its XML.

The nodes of one document with the same path and folded value share one
value index entry: the key holds the first node's label, and the value
lists the nodes with their labels (prefix-compressed after the first),
flags and exact values, closed at 768 bytes. Wrapper markers are listed
per path and document the same way. Document IDs in these keys take a
length byte and their significant bytes, so they still sort like numbers.

Chosen over packing keys inside B-tree pages, which would save about as
much but change the page format. In the 10 MB test dictionary the value
index drops from 1.74 to 1.18 times the XML size.
