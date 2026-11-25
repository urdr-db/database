- `urdr-xq-functions`: indented `fn:xml-to-json` output puts a space after
  each key's colon (X-05).
- `urdr-xslt`: a `filter` or `shallow-descent` stylesheet function must have
  a striding body and a `deep-descent` one a crawling body, as the
  streamability rules say; a grounded body is `XTSE3430` (X-05).
- `urdr-xslt`: with `on-no-match="deep-skip"` a document node still applies
  templates to its children (X-05).
- `urdr-xslt`: a single step on any forward axis, not just `child` and
  `attribute`, takes its node test's default priority, and
  `document-node(element(*))` takes that of `element(*)` (X-05).
