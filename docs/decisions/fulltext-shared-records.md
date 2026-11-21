# Shared full-text records, packed when compacting

Taken on 20 Nov 2026, for work package FT-02.

A newly stored document gets postings records of its own in the
full-text index, one or more per word, so two transactions storing
different documents never write the same record. Before the server
compacts a database, it packs each word's postings of all documents
into shared records of about 640 bytes. Removing or replacing a document
whose postings were packed rewrites the shared records that hold it.

In the 10 MB dictionary benchmark this takes the full-text index from
0.80× to 0.35× the XML, and the whole data file to about 3.3×.

Chosen over sharing records on every save, which keeps the index small
at all times but makes every save rewrite shared records (more log, and
parallel saves conflict more often), and over records per document
only, which never conflict but leave the data file near 3.8×. The cost:
after packing, two transactions that change different documents with
words in common can conflict, and one of them must retry.

Updated on 21 Nov 2026: building an index over documents already
stored, such as declaring one on a full collection, writes their
postings straight into shared records, since one transaction writes
them all and nothing else can conflict with it. On the 100 MB
dictionary benchmark this takes the build from 32 to 13 seconds
and leaves nothing for the compaction to pack.
