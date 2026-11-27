# Write locks keep a copy of every key (deferred)

**Replaced** on 27 Nov 2026 by decision `hashed-write-locks`: locks now
keep a 64-bit hash of the record instead of the key.

Taken on 25 Nov 2026 (Martin): leave as is for now, and revisit when
needed.

A transaction takes a write lock on every key it writes or deletes
(`urdr-txn`, `txn.rs`). Each lock holds the key twice until the
transaction ends: once in the database's lock table
(`HashMap<(tree, key), owner>`) and once in the transaction's own list,
which releases them. With the per-entry overhead, that is roughly 100
bytes or more per key, and a store or replace of a big document writes
millions of keys (chunk parts, path, value, full-text and range
entries).

**Measured** with `urdr-storebench` on XMark, 1 GiB page cache, with a
full-text index on `//item` and a range index on `//item/@id`, after
documents over 16 MB were stored and indexed a part at a time:

- 1 GB document: the store peaks at about 3.9 GB, of which about 1.8 GB
  is mostly these lock copies. Replacing it takes about 9 minutes and
  peaks at 5.6 GB, since the old version's deletes and the new version's
  writes are all locked in one transaction.
- 94 MB document: replacing it takes 31 s and peaks at 1.2 GB.

**The option deferred** ("D3 B"): stop copying keys no other transaction
can contend for, such as the keys of a document ID the transaction has
just allocated, or keep locks in a more compact form. Expected gain: the
peak of a 1 GB store or replace roughly halves (to about 2 GB for the
store); below 100 MB the saving is small (about 150–200 MB of 626 MB at
94 MB), and normal-sized documents see none. Store time might improve by
a few percent. Risk: it changes MVCC conflict detection, the most
delicate part of the storage core, so a mistake could let two
transactions overwrite each other's writes; it needs the maintainer's
review.

**Revisit when** someone really replaces or stores documents of several
GB and runs short of memory, or when the memory limit of a deployment
is close to these peaks.
