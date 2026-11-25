# Streamed transformations run in their own executor

Taken on 25 Nov 2026, for work package X-05, by the maintainer's choice.

A transformation that starts in a streamable mode runs in a separate
streaming executor (`urdr_xslt::stream`) that reads the input as parser
events and writes the result as it is made, so memory is bounded by the
depth of the document and the largest node a rule needs whole, not by the
size of the document. The executor does not evaluate XPath itself. For each
node it builds a small tree (the node's ancestors with their attributes and
the node, without children) and runs the node's mode on it with the shared
engine, from a module generated for streaming. Where the rule applies
templates to the children, the generated module leaves a marker in the
result; the executor writes what came before it, streams the children, then
writes the rest. A rule that needs more of its node reads that node whole,
below its ancestors, and runs as usual. Built-in rules for nodes no rule can
match are applied by the executor without the engine.

This updates decision [`xslt-shared-engine`](xslt-shared-engine.md): the
XPath runtime stays single, but template dispatch for streamed modes has a
second driver. Chosen over teaching the shared evaluator to run over a
one-pass event source, which would touch every axis and function of the
engine, and over keeping the whole-document run, which cannot transform
documents larger than memory. Stylesheets the executor does not stream yet
(accumulators, `xsl:result-document`, `xsl:merge`, `xsl:fork`,
`position()` in rules, schema awareness, serialization parameters other
than the method, `omit-xml-declaration` and `standalone`) run on the whole
document as before.

The executor takes its events pushed one at a time (`Streamer::start`), so
the server streams documents stored in the database too: it reads their
chunks a few at a time on one snapshot that stays on the database's
thread, and never builds the source as a tree.
