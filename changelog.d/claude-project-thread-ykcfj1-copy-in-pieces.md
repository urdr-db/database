- `urdr-engine`, `urdr-txn`, `urdr-bufmgr`: a backup no longer makes other
  requests wait. It copies the database a piece at a time, as it was when
  the backup began, while reads and writes go on. On a 1 GB dictionary the
  longest wait during a backup fell from 56 s to 35 ms, and the backup
  itself takes 24 s instead of 56 s. A backup no longer fails while a
  transaction is open. Index builds and compactions wait for a running
  backup (decision `copy-in-pieces`).
