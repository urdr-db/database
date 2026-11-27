- `urdr-xdm`: a node handle counts for its thread, not in the count all
  threads share (decision `values-per-thread`, step 5; follows P1-05).
  A thread holds a tree once (`LocalTree`) and its handles count that
  hold; `NodeHandle::other` and `LocalTree::node` give another node of
  the tree, and `NodeHandle::of` a node of a tree by the hold the
  thread already has. `NodeHandle`, and so every item, sequence, map,
  array and function item, is no longer `Send` or `Sync`: to another
  thread a value goes in the sent form. `ThreadBound` and the check
  build with `--cfg urdr_local_values` are gone. Measured on two TEI
  stylesheets, a transformation is 3% and 11% faster on one thread and
  21% and 36% faster on four. Results do not change.
