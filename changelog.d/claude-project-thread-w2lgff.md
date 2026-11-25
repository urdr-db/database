- `urdr-engine`: `count`, `exists` and `empty` over a path from a collection or document
  (`count(collection("db/dict")//lemma)`) are answered from the path index, and `count`,
  `exists` and `empty` of a collection itself from the catalog, without reading a document.
  `(…)[1]`, `(…)[position() le N]`, `head(…)` and `subsequence(…, s, l)` over such a path
  read only the first documents with hits. Only these exact shapes count; anything else
  reads every hit as before, with the same answer (performance review, finding R1).
  On the 100 MB dictionary `count(collection("db/dict")//lemma)` went from 2.9 s to 8 ms,
  `(…)[1]` from 2.9 s to 8 ms, and `count(collection("db/dict"))` from 1.9 s to 0.05 ms.
- `urdr-engine`: `count(ft:search(…))` in XPath 1.0 compatibility mode no longer fails
  with `FODC0002`: the count from the full-text index is asked for in that mode too.
- `urdr-xq-plan`: a step predicate that asks for `position()` or `last()`, such as
  `collection("db/dict")//entry[position() le 2]` or `//sense[last() = 1]`, counts among
  each parent's children again. As a filter over an index scan it counted among every
  node the index lists, so such queries gave too few nodes.
- `urdr-index`: `PathIndex::count_each` counts a path's nodes per document from the index
  entries, without decoding their labels.
- `urdr-xq-exec`: hosts can count for the evaluator: `IndexResults::scan_count` and
  `AvailableDocuments::collection_count`.
