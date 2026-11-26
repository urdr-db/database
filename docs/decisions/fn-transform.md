# `fn:transform` reads its stylesheet when the call runs

Taken on 22 Nov 2026 by Martin, for work package X-03.

**Choice.** A query that calls `fn:transform` reads the stylesheet, its
imported and included modules and the documents it names with literal
`fn:doc` and `fn:collection` arguments when the call runs, from the
databases, with the permissions of the user running the query. The
evaluator hands the call to a `Transformer` the host supplies
(`urdr-xq-exec`), as `fn:load-xquery-module` uses a `ModuleSource`; the
engine's runs `urdr_xslt::call_transform` over its own loader. The
transformation shares the query's `Interrupt`, so its time and memory
limits cover it.

**Alternative.** Reading everything before the query runs, like the
documents a query names with literal `fn:doc` calls. That keeps one
snapshot for the whole query, but works only when the options map is
written out literally in the query: a stylesheet address computed in the
query, or a stylesheet built in the query, would fail.

**What it costs.** A query that calls `fn:transform` can see documents
stored after it started, because the stylesheet's reads take a newer
snapshot than the query's own. The read happens on the evaluating
thread, which otherwise never waits for storage.

**Options.** `stylesheet-location` (resolved against the query's base
URI, or `urdr:/`, so `/database/path` names a stored stylesheet),
`stylesheet-node`, `stylesheet-text`, `stylesheet-base-uri`,
`source-node`, `global-context-item`, `initial-match-selection`,
`initial-template`, `initial-mode`, `stylesheet-params`, `static-params`,
`base-output-uri` and `delivery-format` `document`, `serialized` or
`raw`; since 23 Nov 2026 also `initial-function` and `function-params`,
`template-params`, `tunnel-params`, `serialization-params`,
`requested-properties` (a property Urdr does not have is `FOXT0001`) and
`post-process`, which the evaluator applies since it calls function
items. Delivery `saved` answers `FOXT0002`; unknown options are
ignored. Since 26 Nov 2026 a package runs directly too: `package-name`
with an optional `package-version` (a version or a range as
`xsl:use-package` writes it; the highest version in it runs, any version
without it) finds the package where `xsl:use-package` would, in the
database that `stylesheet-base-uri` or else the query's base URI names,
and `package-location`, `package-node` and `package-text` are read as
their `stylesheet-` counterparts are. A package or version the host does
not have was `FOXT0003` at first. Until then every package option
answered `FOXT0002`. Since 26 Nov 2026 (the maintainer's answer on a
decision card) a stylesheet or package that cannot be read answers
`FOXT0002`: one that is not stored, one the user may not read or trust,
a package or version the host does not have, a stylesheet node that
cannot be written out. Functions and Operators names no code for this
case; the XSLT 3.0 test suite (`transform-001`) expects `FOXT0002`, and
the option that names the stylesheet is what is wrong. `FOXT0003` stays
for a source node that cannot be read and for failures of the
transformation without a code of their own. A stylesheet given as `stylesheet-text` has the base URI
`stylesheet-base-uri` gives, resolved against the query's, and none
without it. A failure inside the transformation raises the XSLT error
code (Functions and Operators: `FOXT0003` only when there is no more
specific code), with its place in the message; until 23 Nov 2026 every
such failure was `FOXT0003`. Without a host `Transformer`, the evaluator
answers `urdr:NIMP0001`, as for any feature not implemented.
