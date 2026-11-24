- `urdr-xq-functions`, `urdr-xml-parse`, `urdr-xdm`: new functions `urdr:unparsed-entity-uri`
  and `urdr:unparsed-entity-public-id` read the unparsed entities a document's DTD declares,
  which in-memory trees now keep (X-04).
- `urdr-xslt`: `fn:unparsed-entity-uri` and `fn:unparsed-entity-public-id` return the
  document's entities, with `XTDE1370` and `XTDE1380` (X-04).
- `urdr-qt3-runner`: the XSLT runner reads the external DTDs and entities of test source
  documents (X-04).
