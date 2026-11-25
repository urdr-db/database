- `urdr-xq-plan`: the static typing feature now types updating
  expressions (XQuery Update 1.0, section 4.5): `check_static_types`
  raises `XUTY0004` to `XUTY0013` and `XUTY0022` where an operand of
  `insert`, `delete`, `replace`, `rename` or `copy` may not be what the
  update needs, and `XPTY0004` for a new name that may not be a QName or
  string. A path from an `item()` now selects what it would from a node
  of any kind. The XQUTS runner offers `static-typing` and checks types
  for the tests that need it (X-05).
