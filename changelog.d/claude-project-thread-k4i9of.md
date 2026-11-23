- `urdr-xq-plan`: the path and full-text index hooks see through variables
  bound to `fn:collection` and `fn:doc` calls (`let`, nested `let`,
  `declare variable`, function parameters, `for $d in collection(...)
  return $d//x`), to paths from them used once, and to literal search
  queries, so `let $c := collection("db/c") return ft:search($c//lemma, "x")`
  uses the index and reads only the documents with hits, as the query
  written out does. Add `inline_document_sources`.
