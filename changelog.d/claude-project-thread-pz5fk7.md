- `docs`: refresh the user guide to `main` at `4e768cb`: the Rust client's `timeout` covers only
  connecting and logging in, when compaction waits or is refused, which queries still read a whole
  collection first, measured memory of whole-collection queries, and the 22 Dec QT3 run (same pass
  rates).
