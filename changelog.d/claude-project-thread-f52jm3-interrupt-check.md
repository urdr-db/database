- `urdr-xq-exec`: the check for cancelling and the time limit, which a query makes at every node
  it visits and every turn of a loop, no longer uses an addition that locks. A reservation of a
  query without a memory limit holds no share in the interrupt. No result changes (follows
  P1-05).
