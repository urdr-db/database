- `urdr-xdm`: a value counts for its thread, not in counts all threads
  share (decision `values-per-thread`, step 5; follows P1-05). A thread
  holds a tree once (`LocalTree`) and its node handles count that hold;
  `NodeHandle::other` and `LocalTree::node` give another node of the
  tree, and `NodeHandle::of` a node of a tree by the hold the thread
  already has. The storage of a sequence, a map and an array, and a
  function item with its body (`FunctionItem::new` takes an
  `Rc<dyn FunctionBody>`), are held by counts of the thread too.
  `NodeHandle`, and so every item, sequence, map, array and function
  item, is no longer `Send` or `Sync`: to another thread a value goes
  in the sent form. `ThreadBound` and the check build with
  `--cfg urdr_local_values` are gone. Measured on ten stylesheets, a
  transformation is up to 13% faster on one thread, and on four threads
  nine of the ten are now level with one thread or faster (TEI to HTML
  2.6 times, `odd2relax` 1.9 times). Results do not change.
