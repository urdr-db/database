# Full-text search functions

Taken on 21 Nov 2026, for work package FT-03. Fills in decision 67.

Queries search full text with three functions in namespace `urn:urdr:ft`,
whose prefix `ft` every query knows, like `fn` and `map`:

- `ft:search($nodes, $query, $options?)` returns the nodes of `$nodes`
  that match `$query`, best first by BM25, ties in document order. Each
  node is one unit, read and ranked as a full-text index reads its units.
  Option `limit` keeps only the best so many.
- `ft:score($node)` gives the best score an `ft:search` of the same query
  gave the node, 0 if none found it. Remembering the scores keeps
  `ft:search` returning plain nodes, so its results go on in paths and
  FLWORs like any other nodes; taking the best score makes the answer
  independent of the order in which the evaluator runs the searches.
- `ft:snippet($node, $query, $options?)` returns a `snippet` element in no
  namespace with about `width` bytes (default 160) of the node's text
  around its first matching word, each matching word in a `mark` element
  and `…` where text was left out. No namespace keeps it easy to show and
  to read from JSON.

`$query` is in a search-box syntax: words, `"phrases"`, prefixes (`neb*`),
`AND` (also implied between parts), `OR`, `NOT` inside `AND`, and
parentheses, with operators in capitals. An invalid query raises
`urdr:FTQY0001`.

When no full-text index covers `$nodes`, `ft:search` searches the nodes
directly, so it gives the same answer with or without an index; `EXPLAIN`
shows whether an index answered it. The maintainer chose this over an
error on 21 Nov 2026.

An index answers `ft:search` over its unit paths from `collection(...)`
or `doc(...)`. Searching exactly its units gives the hits and scores of a
direct search over the same nodes; searching some of them, or one
document, ranks the hits among all the index's units, which keeps the
search to the index and the documents with hits.
