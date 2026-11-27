- `urdr-xq-exec`: every value that goes from one thread of a query to
  another goes in the form that crosses threads and is read there as a
  value of that thread (decision `values-per-thread`, step 3; follows
  P1-05): the items, variables and dynamic context of a divided loop,
  what its turns give, the tables a run shares, kept runs and function
  items. Results do not change. A run that one thread works on fills the
  shared tables only when its first loop is divided or when it is kept.
  `evaluate_kept` takes the `DynamicContext` by value, and
  `RaisedError::value` is a `SentSequence`.
- `urdr-xdm`: `FunctionBody` and `SentFunction` (a function item's body
  says how it crosses threads), `Sending` and `Reading` (what a value
  holds in several places is sent once), `Crossed` (a thread sends and
  reads a long sequence once), and `SentNode` compares, hashes and
  orders as its node does.
- `urdr-xq-update`: `SentUpdates`, a pending update list in the form
  that crosses threads.
