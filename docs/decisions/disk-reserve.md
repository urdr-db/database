# Free disk space is kept in reserve

Taken on 23 Dec 2026 by Martin, after the security and reliability check of 22 December.

**Choice.** While less than 256 MiB of the disk are free, Urdr refuses requests that add data. Reading, deleting, dropping and compacting go on. The setting is `[storage] disk_reserve` in `urdr.toml` (`--disk-reserve`, `OpenOptions::disk_reserve_bytes`); 0 keeps nothing in reserve.

**Why.** Even deleting writes: every change goes to the log before it goes to the data file. On a disk that is full to the last byte nothing can be deleted from inside Urdr, and after a restart a database may not open, because recovery writes too. The reserve works like a car's reserve tank: the needle says empty while there is still enough to reach the next station.

**What is refused** with `urdr:STOR0001`, before anything is changed:

- storing and replacing documents and files, updates that change, rename or `put` documents, and creating databases, collections and indexes;
- backups, uploads of backups, and restores. The free space is that of the disk the backups folder is on, and for a restore, that of the databases.

What a request adds counts too: an XML document at four times its size, about what it takes with its indexes before its database is compacted (3.8 times, [measured](../guide/measurements.md)); a file at twice its size, once in the log and once in the data file; an uploaded piece and a restored backup at their own size. So one large document does not use up the reserve.

**Bulk imports.** An import stores the documents first and builds their indexes at the end (decision `bulk-import`), which takes more space than the documents. Before the build, the space it may take at its peak is estimated from the stored size of the documents: three times for the value index, once more each for range and full-text indexes, and twice for the documents of other collections, whose entries are copied. In a trial of 330 MB of XML, the build took 1.6 times at its peak, with the value index alone. If the disk has no room for that, the indexes stay deferred: every query gives the same answers, more slowly, and they are built by themselves once there is room and the database is idle. A database with deferred indexes used to build them before it opened; without room it now opens without them, so a full disk no longer keeps it closed.

**What goes on.**

- Deleting documents, with a request or with `urdr:delete-document`, dropping indexes, collections and databases, and deleting backups. An update that deletes nodes inside a document stores a new version of it and is refused.
- Compacting. The copy's size is not known before it is made, because it leaves out what was deleted, so the copy is watched: it stops when only half the reserve is free, and leaves the database as it was. A backup's copy is watched the same way and leaves the whole reserve.

**Checkpoints come sooner on a disk that is getting full.** What was logged since the last checkpoint is still to be written to the data file, up to 256 MiB of log for each database. Without this, the free space measured would be gone at the next checkpoint. So a checkpoint is due after an eighth of the free space was logged, if that is less, but not under 16 MiB.

**What it costs.** One question to the operating system about free space for each request that adds data. It answers from memory, in about a microsecond; storing a document waits for the disk a thousand times longer.

**What it does not promise.** Other programs can fill the disk, and some work grows larger than counted, such as creating a range index on a big collection. Then a write fails as it did before: what was confirmed is safe, and the database takes changes again by itself once there is room.

**Not chosen.**

- *A share of the disk*, such as 5%: 50 GB of a 1 TB disk would never be used.
- *No reserve*: a full database can be read, but only somebody with access to the machine can make room.
- *Counting the free pages inside a data file as room.* Deleted documents leave room in the file that the next ones use, so storing could go on for a while without the disk getting fuller. The log still grows first, and how much of the freed room a new document can use is not known before. Compacting gives the room back to the disk.
