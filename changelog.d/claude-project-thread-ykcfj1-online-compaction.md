- `urdr-engine`, `urdr-txn`, `urdr-catalog`, `urdr-bufmgr`: reads and writes go on during a
  compaction. It copies the database a piece at a time, adds what changes
  meanwhile, and replaces the files at a quiet moment. On a 1 GB
  dictionary the longest wait fell from 52 s to 0.65 s, and the
  compaction takes 47 s instead of 70 s. If open transactions or long reads leave no
  quiet moment for ten minutes, it gives up and leaves the database as it
  was (decision `online-compaction`).
- `urdr-server`: stopping the server ends running backups and compactions
  instead of waiting for them.
