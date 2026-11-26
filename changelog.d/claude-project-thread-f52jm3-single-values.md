- `urdr-xq-exec`: an operand, a FLWOR `return` or a `let` that is a
  literal, a variable of one item, the context item, an addition or a
  unary minus is computed directly instead of through a stream of items,
  and two integers skip the general numeric promotion. A loop turn such as
  `for $i in 1 to N return $i + 1` takes about 1,100 CPU instructions
  instead of about 3,000 and one allocation instead of six; a call of a
  declared function takes about 2,900 instead of about 4,600. Results and
  errors are unchanged (performance review finding Q4, stage 1).
