- `urdr-xslt`: a stylesheet function declared `new-each-time="no"` keeps
  its results for the run, so calls with identical arguments return the
  same nodes; `cache="yes"` keeps the results of calls that made no new
  node and wrote no message, so doubly recursive functions such as
  Fibonacci run in linear time (X-05).
- `urdr-xq-exec`: the results of `memo` functions are also kept for
  arguments that hold atomic values or several items, keyed by type and
  value; `%Q{urn:urdr:internal}memo-unobserved` keeps a result only
  when the call cannot be told from a second run (X-05).
