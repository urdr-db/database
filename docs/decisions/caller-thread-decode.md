# Documents are decoded on the caller's thread

Taken on 25 Nov 2026 by the maintainer, after the performance review of
that day (finding R3: one thread per database, one job at a time).

Each database has one thread that owns its storage and does one job at
a time (decision `parallel-builds`). Reading a stored document was one
such job from start to finish: fetch its chunks, decompress them, decode
their records and link the nodes. The last three need no storage and
were 75 to 90% of the thread's time, so four clients got little more
done than one, and one scan of a collection made every lookup on that
database wait for seconds.

Now the database's thread only fetches the chunks as stored, and the
thread that asked decodes them itself:

- `NodeStore::read_encoded` and the new `NodeStore::read_partial_encoded`
  give a document's chunks, or the chunks a partial read needs (decision
  `partial-reads`), without decompressing them. Their `decode` gives what
  `read` and `read_partial` give, and runs on any thread.
- The engine's reads of documents for queries, `fn:doc`,
  `fn:collection`, transformations and `RetrieveDocument` are built on
  them (`urdr-engine`, `doc_reads.rs`).
- A job fetches about 256 KiB of chunks, or as much as it gets in a
  millisecond when the pages are not in memory. What is left of a bigger
  read stays on the database's thread with the read's snapshot, and the
  caller asks for the next batch with one job each. Other callers' jobs
  run between the batches. Every batch reads the same snapshot, so the
  result is what one job would have read. A read that fits in one batch,
  as an indexed lookup's does, is still one job.
- A read inside an open transaction is always one job, because the
  transaction may change or end between two jobs.
- A compaction closes the database, which would end the snapshots of the
  reads waiting for batches. It waits until they are done; while it
  waits, new reads are fetched in one job each, so it cannot wait for
  ever (the maintainer's choice, over starting the interrupted reads
  again and over refusing the compaction). A read whose caller asked for
  no batch for five minutes is dropped.

Measured with `urdr-readbench` on the 100 MB dictionary (584 documents of
171 KB, warm cache, 4 cores), before and after:

| Measure | Before | After |
| --- | --- | --- |
| Whole documents per second, 1 client | 190 | 209 |
| Whole documents per second, 4 clients | 401 (2.1x) | 750 (3.6x) |
| Indexed lookups per second, 1 client | 2,116 | 2,570 |
| Indexed lookups per second, 4 clients | 3,259 (1.5x) | 8,014 (3.1x) |
| Slowest lookup beside scans of the collection | 1,948 ms | 21 ms |

One client gets faster too, because a document is now made and freed on
the same thread, which the allocator serves faster.

Chosen over switching between jobs whenever one waits for the disk (no
help when the data is in memory, the common case, and it makes the
single-threaded storage code re-entrant), over storage that several
threads use at once (the largest gain in the long run, but it conflicts
with the single-thread crash simulator of decision `parallel-builds`
and is a redesign of the transaction and buffer layers), and over
leaving it. To be measured again before deciding on many reader threads
with one writer.

What still holds the database's thread for long: looking up an index
that has very many hits (`collection("db/c")//lemma` over a whole
dictionary is one job of about half a second at 100 MB), and a partial
read of a target with a very big subtree, which is fetched in one job.
The on-disk format does not change.
