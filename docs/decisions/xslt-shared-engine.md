# Stylesheets compile into the shared query tree

Taken on 21 Nov 2026, for work package X-01.

`urdr-xslt` compiles a stylesheet into the same syntax tree XQuery uses
(`urdr-xq-syntax`), then runs it through the shared analyzer, planner and
evaluator. Every XPath expression, pattern, sequence type and attribute
value template is parsed by the shared parser from one text buffer that
holds all of the stylesheet's expressions, so error spans map back to the
line and column in the stylesheet. XSLT instructions become query-tree
expressions (constructors, FLWOR and calls to internal functions for
template dispatch), and what the query tree cannot express yet is added to
the shared engine, agreed with the query-engine work first.

Chosen, with the maintainer, over an XSLT-only interpreter that calls the
XPath evaluator for each expression, which would duplicate the runtime that
invariant 11 keeps single and give XSLT none of the planner's optimizations,
and over translating stylesheets to XQuery text, which loses error
positions and cannot express modes, `next-match` or tunnel parameters
cleanly.
