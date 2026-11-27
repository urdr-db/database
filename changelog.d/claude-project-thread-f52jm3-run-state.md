- `urdr-xq-exec`: the state of a running query is split into what one
  thread has to itself and what all threads of a run share, the first
  step toward a query that uses several cores (decision `query-cores`).
  One thread still evaluates a query and nothing a query gives changes
  (follows P1-05).
