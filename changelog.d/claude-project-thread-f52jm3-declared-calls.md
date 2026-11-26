- `urdr-xq-exec`: a call of a declared function binds an argument and
  computes a body that are one value without a stream of items, passes a
  single value that already has the declared type without converting
  it, and is itself computed as one value where the function can give at
  most one item. `$v instance of T`, `exists($v)`, `empty($v)` and a
  conditional used as a condition answer without a stream. A declared
  call takes about 2,100 CPU instructions instead of about 2,900, and a
  node copied by the identity stylesheet about 17,300 instead of about
  21,100. Results and errors are unchanged (performance review finding
  Q4, stage 3).
