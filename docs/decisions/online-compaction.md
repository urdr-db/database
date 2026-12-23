# A compaction runs beside other requests

Taken on 23 Dec 2026 by Martin, on two decision cards ("Backups and
clean-up without pauses" and "Wait for a quiet moment, then give up"). It
changes how decisions 77 and `compaction-schedule` make the copy; what a
compaction does, and when one runs, stay the same.

**The problem.** A compaction was one job on the database's thread, which
does one job at a time. Every other request, reads too, waited for the
whole copy: 52 seconds for 1 GB of XML.

**The choice.** Think of moving a shop to a tidier building. The old shop
stays open while the shelves are copied. What is sold meanwhile is noted
and corrected in the new shop, again and again, until the list is short.
Then the door closes for a moment, the last corrections are made, and the
sign is moved.

- The copy is made like a backup's (decision `copy-in-pieces`), from one
  snapshot, a piece at a time.
- The database notes which records change meanwhile. They are read again
  and put into the copy, round after round, until at most 2,000 changes
  are left. Beside someone who saves without a break that number grows, to
  at most 128,000. When that is not enough either, changes are slowed down
  until the compaction has ended (decision `checkpoints-beside-jobs`).
- Changes are put into the copy in key order and without a log. The copy
  is thrown away after a crash, so it needs none; with one, and in small
  groups, a single client that saved documents of 171 KB without a break
  changed the database faster than the copy could follow.
- Then the copy waits for a **quiet moment**: no open transaction, no
  streamed transformation, no query that holds a snapshot, no read between
  two batches, no backup. The database's thread hands over the last
  changes, the copy is finished, and the database is closed and opened
  again on the new files.
- The old files are given back to the system a piece at a time, on the
  compaction's own thread. Giving back a few gigabytes at once kept the
  disk busy for almost a second, right after the switch.
- Value indexes that an import left for later are not built at that
  moment, as they are at a start, but when the database is idle.

**When nobody leaves a quiet moment**, the compaction waits for up to 10
minutes, adding what changes meanwhile. Then it throws the copy away and
fails; the database is as it was. After five seconds of waiting, new reads
are fetched in one job each, so that short reads leave a gap. Chosen over
holding back new requests until the open work has ended (one forgotten
transaction would stop everybody for minutes) and over refusing at once
when something is open at the end (the whole copy would often be for
nothing). A compaction asked for while a transaction is open is still
refused at once: that transaction is most often the caller's own.

**What changes for users.**

- Reads and writes go on during a compaction, more slowly, because it
  takes its share of the database's thread.
- A compaction no longer fails because a query with computed addresses or
  a streamed transformation runs; it waits for them.
- It can fail after 10 minutes, on a database that is never quiet.
- It takes several times longer beside someone who saves without a break,
  and the last step then takes seconds instead of a tenth of one.
- Old versions of what changes meanwhile are kept until the switch, so the
  old data file may grow until it is replaced.
- Stopping the server or dropping the database ends a compaction or a
  backup with an error; nothing of it is left.

**A crash** at any moment is as safe as before: until the marker is
written, the old files are the database; from then on the copy is, which
then holds every committed change (`docs/storage/mvcc.md`).

Measured on the 1 GB dictionary (5,827 documents, 28 million records, 4
cores), with lookups, reads of documents and small saves going on:

| Right after saving 260 documents of 171 KB | Before | After |
| --- | --- | --- |
| Longest wait of a request | 52 s | 0.65 s |
| Usual time of a lookup | does not run | 5.2 ms (1.9 ms without a compaction) |
| The compaction | 70 s | 47 s |

The 0.65 s are a checkpoint of what was saved before. Without those saves
the longest wait was 0.1 s, and the compaction took 27 s.

Decision `checkpoints-beside-jobs` later made saving faster, and has newer
numbers for what follows. On 100 MB of the same dictionary, beside clients that save documents of
171 KB without a break:

| | One client | Three clients |
| --- | --- | --- |
| The compaction | 73 s | 139 s |
| Longest wait of a request | 1.7 s | 7.9 s |

Three such clients make requests wait for up to 7 seconds without a
compaction too.
