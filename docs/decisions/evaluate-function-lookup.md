# `fn:function-lookup` inside `xsl:evaluate` finds the XSLT functions

Taken on 26 Nov 2026, from the maintainer's answer on a decision card
("Support the lookup", asked "Let function-lookup inside xsl:evaluate
find XSLT functions such as document()?").

- **Choice.** In the target expression of `xsl:evaluate`,
  `fn:function-lookup` finds the functions XSLT adds to the standard
  function namespace (`document`, `key`, `system-property`, `current`
  and the rest), as it does in every other expression of a stylesheet.
  Calling one of them by name there stays a static error of the target
  expression (`XTDE3160`).
- **What the Recommendation says.** Section 10.4.1 leaves the XSLT
  functions out of the static context of the target expression on
  purpose, so a call by name is an error. Section 10.4.2 says the named
  functions of its dynamic context, which `fn:function-lookup` reads,
  include those of the static context "and may also include an
  additional set of functions that are available dynamically but not
  statically". Finding them and not finding them both conform. Before
  this decision the lookup gave the empty sequence, and calling that is
  `XPTY0004`.
- **How.** The engine compiles the target expression
  (`xpath:evaluate`, decision [`xsl-evaluate`](xsl-evaluate.md)) and
  does not know the XSLT functions. `xpath:evaluate` takes one more
  option, `function-lookup`: a function of a name and an arity that
  `fn:function-lookup` in the expression asks when it has found
  nothing itself. `urdr-xslt` passes one that knows the XSLT functions.
  The functions the expression has are found first, without asking.
- **What a function found this way does.** What a reference to it
  written in the stylesheet at the `xsl:evaluate` instruction would do.
  A function that needs a focus a function item does not have
  (`current`, `current-group` and the like) raises its error when
  called. `document` reads what the stylesheet could read.
- **What it does not open.** Private functions of the stylesheet stay
  hidden from the target expression, by name and by lookup. An
  expression already reads documents with `fn:doc`, with the
  permissions of whoever runs the stylesheet, so `document` gives it no
  document it could not read before.
- **The test.** One holdout test of the XSLT 3.0 suite asks for this
  lookup. It then reads a document from a web server, which the suite
  runner does not do, so it still fails, now with the tests that need
  the network.
- Rejected: leaving the lookup empty (conforming, and nothing to
  build), and raising `XTDE3160` from the lookup, which the test also
  accepts but which is not what `fn:function-lookup` may do: it gives
  the empty sequence for a function it does not find.
