- `urdr-xq-exec`: a function item made in one query run and called in
  another, as a query can get one from `fn:transform` with raw delivery,
  no longer runs whichever declared function of the calling query has the
  same number. A named reference to a declared function of another run,
  and an inline function that calls a declared function or reads a global
  variable of its program, now raise `XPTY0004` ("the function item
  belongs to another query") when called; an inline function that needs
  nothing of its program is called as before.
