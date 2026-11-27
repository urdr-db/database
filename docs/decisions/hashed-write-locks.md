# Write locks are kept by a hash of the record

Taken on 27 Nov 2026 (Martin). Replaces decision `write-lock-copies`.

A transaction's write lock on a record is a 64-bit lock ID, a SipHash of
the tree and the key with secret keys drawn at random each time the
database opens (`urdr-txn`, `db.rs`: `lock_id`). The lock table maps lock
IDs to transactions, and a transaction keeps the list of its lock IDs to
release them. No key is copied.

One record always has the same ID, so two writers of one record still
conflict. Two records whose IDs collide also conflict: the second writer
gets `WriteConflict`, which it may retry, as for any conflict. Garbage
collection skips a deletion marker whose ID a writer holds, as it skips
one a writer holds. Two transactions running at once with 700,000 locks
each collide with odds of about 1 in 40 million; the keys are secret and
change at every open, so colliding keys cannot be made on purpose. Locks
are never stored, so the formats are unchanged.

**Measured** with `urdr-storebench` on XMark at scale 1 (104 MB, 697,530
value-index entries): commit, which drops the table, goes from about
0.5 s to 0.1 s; peak memory drops by about 70 MB and memory after the load
by about 90 MB; the load runs about 4.8% fewer instructions.
