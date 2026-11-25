- `urdr-xq-exec`: an operand, a FLWOR `return` or a `let` that is a
  literal, a variable of one item, the context item, an addition or a
  unary minus is computed directly instead of through a stream of items,
  and two integers skip the general numeric promotion. A loop turn such as
  `for $i in 1 to N return $i + 1` takes 1,109 CPU instructions instead of
  3,026, and a call of a declared function 2,930 instead of 4,592. Results
  and errors are unchanged (performance review finding Q4, stage 1).
