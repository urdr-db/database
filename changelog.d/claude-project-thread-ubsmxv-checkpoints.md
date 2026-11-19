- `urdr-engine`: database threads checkpoint between requests, after every 64 MB of log
  and after 30 s idle, so old versions are collected while the server runs (P1-10).
- `urdr-txn`: `Database::checkpoint_if_due` and `Database::log_since_checkpoint` (P1-10).
