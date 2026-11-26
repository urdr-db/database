# `xsl:evaluate` runs on an engine function for dynamic XPath

Taken on 24 Nov 2026, with the maintainer, for work package X-04.

`xsl:evaluate` compiles its target expression while the stylesheet runs.
The shared engine does this with one function, `xpath:evaluate($expression,
$options)` in the namespace `urn:urdr:xpath`. The options map gives the
expression's static context and its values:

- `namespaces`: prefixes and URIs, with `""` for the default element
  namespace;
- `base-uri` and `default-collation`;
- `variables`: a map from QNames to values, which are the in-scope
  variables;
- `functions`: named function items the expression may call by name;
- `function-lookup`: a function of a name and an arity that
  `fn:function-lookup` in the expression asks when it finds no function
  itself (added on 26 Nov 2026, decision
  [`evaluate-function-lookup`](evaluate-function-lookup.md));
- `context-item`: the context item, absent when the entry is missing or
  empty.

The expression is analyzed, planned and run as a program of its own
within the same run, as `fn:load-xquery-module` already does. It is
compiled into a function of its variables and context item and kept per
run, so evaluating the same expression with other values reuses the
plan. Static errors keep their own codes. `urdr-xslt` turns them into
`XTDE3160` and passes the stylesheet's public and final functions.

Queries can call `xpath:evaluate` as well; the prefix `xpath` is
predeclared, like `ft` and `validate`. It gives a query no access it
did not already have: the expression runs with the caller's documents,
permissions and limits.

The alternatives were a new expression kind in the shared syntax tree,
which would touch the parser, analyzer, planner and evaluator for one
XSLT instruction, and an XSLT-only callback from the evaluator, which
could not call the stylesheet's functions within the same run.
