- `urdr-txn`: write locks are kept by a secret-keyed 64-bit hash of the
  record instead of two copies of its key; a hash collision counts as a
  write conflict. Committing the XMark (104 MB) load takes about 0.1 s
  instead of 0.5 s, with about 90 MB less memory (decision
  `hashed-write-locks`, P1-10).
