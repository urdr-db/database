# Removing range index entries

Taken on 20 Nov 2026, for work package P1-14c, as one of three cuts to
bring the database to about three times the size of its XML.

The range index no longer keeps a second copy of every entry to find a
document's entries when it is replaced or deleted. It keeps one record
per index and document instead: how many entries the document added and
an order-free checksum of their keys. Removal computes the entries again
from the stored document and deletes them when count and checksum match.
When they do not (a key expression that answers differently now, such as
one reading the clock, or one that fails), it reads the whole index and
deletes every entry of that document, which is slow but leaves nothing
behind. The entry value shrinks to a flag byte and the label length.

In the 10 MB test dictionary the range index drops from 1.41 to 0.61
times the XML size.
