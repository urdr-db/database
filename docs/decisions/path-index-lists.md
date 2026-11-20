# Path index lists

Taken on 20 Nov 2026, for work package P1-14a, as one of three cuts to
bring the database to about three times the size of its XML.

The path index keeps one entry per path and document instead of one per
node. The key holds the path, the document and the first node's label;
the value lists the following labels, each written as the length it
shares with the previous label, the length of the rest, and the rest. An
entry is closed when its list passes 768 bytes. An index of the older
layout is rebuilt when the catalog opens.

In the 10 MB test dictionary the path index drops from 1.01 to 0.13
times the XML size, and the load gets about 30% faster.
