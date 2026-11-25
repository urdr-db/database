- `urdr-txn`: record decision `write-lock-copies`: write locks keep a
  copy of every key for now, which makes replacing a 1 GB document take
  about 9 minutes and 5.6 GB; the measurements and when to revisit are
  in the decision.
