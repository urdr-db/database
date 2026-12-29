- `urdr-catalog`, `urdr-engine`, `urdr-nodestore`: a document an update
  query edits keeps its ID and gets a new version number beside it, the
  first step towards fast small edits to large documents (U-07, #633,
  decision `document-versions`). Version tokens work as before.
- `urdr-engine`: the data format is now version 2. Stop the server and run
  `urdr upgrade` once, or start it with `urdr serve --upgrade`; each
  database is backed up first. A backup made by an older build is brought
  up to date when it is restored.
