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
`raw`. The others the specification defines (`initial-function`,
packages, `post-process`, `serialization-params`, template and tunnel
parameters, and delivery `saved`) answer `FOXT0002`; unknown options are
ignored. Every failure inside the transformation is `FOXT0003`, with the
XSLT error code and place in the message. Without a host `Transformer`,
the evaluator answers `urdr:NIMP0001`, as for any feature not
implemented.
