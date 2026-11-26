- `urdr-xq-exec`: a call of a declared function in the content of an
  element or document constructor builds what the function's body
  constructs straight into that node, instead of building each node as a
  tree of its own and copying it in. This is for a function that declares
  no result type, and also for a dynamic call of a named reference to one
  (`local:row#1`). The nodes, their namespaces and the errors are those
  of the copy; where a body gives an item that cannot be added and raises
  an error of its own later, the first of the two is now the one
  reported. An element made by a function called inside its parent takes
  about 9,300 CPU instructions instead of about 20,800, a node copied by
  the identity stylesheet about 12,000 instead of about 19,300, and a
  node given to a template that makes an element about 18,700 instead of
  about 28,800; `urdr-evalbench` has the first as the case
  `construct-call` (performance review finding Q4, stage 4).
