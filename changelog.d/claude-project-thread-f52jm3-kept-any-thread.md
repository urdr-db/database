- `urdr-xq-exec`: the function items of a kept run (`evaluate_kept`) can
  be called from any thread, also from several at once, and a `KeptRun`
  can be sent to another thread; before, a call from another thread was
  `XPTY0004`. Each thread has a state of its own for the run, and a
  variable or a result of a `memo` function has one value for all of
  them. The second step toward a query that uses several cores (decision
  `query-cores`; follows P1-05).
