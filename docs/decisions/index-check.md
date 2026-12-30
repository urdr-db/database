# A command that checks a database's indexes against its documents

Taken on 29 Dec 2026 by Martin, with the plan for faster small edits (issue #633, work package U-09, question U-D13).

**Why.** An index is a lookup table beside the documents. If an entry were missing, or said something the document no longer says, a query would give a wrong answer and no error: nothing else in Urdr compares the two. So far an edit writes all of a document's entries again, so there is little that can go wrong. Once an edit changes only the entries it must (U-08), a mistake there would stay for as long as the document does.

**What it does.** `CheckIndexes` (protocol 1.21; `urdr check DB`, `\check DB` in the shell) reads every document, works out the entries it should have in the path, value, range and full-text indexes exactly as an index build does, reads every entry stored, and compares. It names each document and index that do not match, how many entries were expected and stored, and what else is known. It also finds entries of documents or indexes that are gone, records it cannot read, and documents it cannot read.

**How it compares.** For each document and index it keeps two small sums, one of the entries the document should have and one of those stored, instead of the entries themselves. Every entry goes in as a 64-bit hash with its place in it, so a changed, moved, missing or doubled entry changes the sum. That needs a few dozen bytes for each document and index, whatever their size. Two different sets of entries have the same sum by chance about once in 2^64; the check is made to find mistakes and damage, not entries someone forged on purpose.

**Beside other work.** The check reads one snapshot, a piece at a time, in turns like those of a backup (decision `copy-in-pieces`), and compares on other threads. Reads and writes go on, and what they change is not part of the check. On 4 cores, 100 MB of dictionary XML in 5 documents with a full-text and a range index (17.9 million entries) took 4.9 s, and a lookup sent meanwhile was answered in 1 to 3 ms (29 Dec 2026). A compaction waits until the check has ended. `Cancel`, a closed connection and a server that stops end it.

**One at a time.** (Added on 30 Dec 2026, security finding M13.) A check decodes one document on each of its threads, outside the memory limits of queries. One person who manages a small database could ask for 64 checks over one connection: 32 checks of 27 MB of XML took 9.3 GB of memory. So one check runs at a time in the whole server and the others wait in line, holding nothing, as queries beyond the server's cap do. `Cancel` works in line too.

**What it leaves out.** Indexes that wait to be built (decision `bulk-import`) are not used by queries and are not compared; the report names their collections.

**It repairs nothing.** A mismatch is a bug in Urdr or a damaged disk, and an automatic repair would hide which. The [guide](../guide/indexes.md#checking-the-indexes) says how to build each index again.

**One false alarm is possible.** A range index whose key is not the same every time it is worked out, such as one that asks for the current date, is reported, because the entries stored are not those the documents give now. Such an index cannot answer queries rightly either.

**It needs `manage` on the database,** as compacting does: it costs as much reading as a backup, and names documents whoever may read them.

**Chosen over** tests alone (they compare every index with a rebuilt one after random edits, and still do, but say nothing about a database in use), and over checking an index each time it is read, which every query would pay for.
