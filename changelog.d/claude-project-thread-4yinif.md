- `urdr-engine`: fix updates whose targets an index scan finds, such as
  `replace value of node doc('db/c/t.xml')//c with 'X'`, saving only the
  matched nodes and their ancestors and losing the rest of the document.
  Queries that change stored nodes in place now read their documents
  whole, and the engine refuses (`urdr:NIMP0001`, nothing changed) to
  save a document it read only in part.
- `urdr-xq-plan`: add `changes_nodes_in_place`.
