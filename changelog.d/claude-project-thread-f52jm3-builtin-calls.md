- `urdr-xq-exec`: what a built-in function does with each argument (cast
  an untyped value, check for a string, keep it) is worked out once per
  function instead of being searched for by name in the type catalog on
  every call, and an argument that is one value is passed without a
  stream of items. A call such as `abs($i)` takes about 2,900 CPU
  instructions instead of about 4,100. Results and errors are unchanged
  (performance review finding Q4, stage 3).
- `urdr-xq-functions`: `BuiltinFunction::index` gives a function's
  position in `FUNCTIONS`, for tables with one entry per function.
