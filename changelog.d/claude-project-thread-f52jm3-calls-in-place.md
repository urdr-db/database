- `urdr-xq-exec`: a call of a declared function in the content of an
  element or document constructor builds what the function's body
  constructs straight into that node, instead of building each node as a
  tree of its own and copying it in. This is for a function that declares
  no result type, and also for a dynamic call of a named reference to one
  (`local:row#1`). The nodes, their namespaces and the errors are those
  of the copy; where a body gives an item that cannot be added and raises
  an error of its own later, the first of the two is now the one
  reported. An element made by a function called inside its parent takes
  about 9,200 CPU instructions instead of about 20,700, and a node copied
  by the identity stylesheet about 11,900 instead of about 19,200;
  `urdr-evalbench` has the first as the case `construct-call`
  (performance review finding Q4, stage 4).
