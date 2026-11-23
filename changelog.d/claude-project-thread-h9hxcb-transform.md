- `urdr-xslt`: `fn:transform` takes every option but packages: `initial-function` and
  `function-params`, `template-params`, `tunnel-params`, `serialization-params` (merged
  with `xsl:output`), `requested-properties` (`FOXT0001` for a property Urdr does not
  have) and `post-process`. A failing stylesheet raises its own XSLT error code instead
  of `FOXT0003`; `source-node` makes the root of its tree the global context item;
  `stylesheet-text` has no base URI unless `stylesheet-base-uri` gives one;
  `static-base-uri()` in a stylesheet is the base URI of its module; and
  `system-property('xsl:supports-namespace-axis')` is `yes`.
- `urdr-qt3-runner`: QT3 runs with `fn-transform-XSLT` and `fn-transform-XSLT30`; a
  source with a URI has that URI as its base and document URI, and `fn:doc` of a
  collection document's URI gives that document (`collection-009`).
