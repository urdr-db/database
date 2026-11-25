- `urdr-engine`: `count`, `exists` and `empty` over a path with one value condition
  (`count(collection("db/dict")//entry[@type = "x"])`, `exists(…//lemma[. = $w])`,
  `count(…//lemma[starts-with(., "pro")])`) are answered from the value index without reading a
  document, when the index decides every hit. `(…)[1]`, `(…)[position() le N]`, `head(…)` and
  `subsequence(…, s, l)` over such a path read only the documents of the first hits. A value
  longer than the index keeps or a wrapper element among the hits reads every hit as before
  (performance review, finding R1, follow-up).
  On the 100 MB dictionary `count(collection("db/dict")//usg[. = "zř."])` (81,044 hits) went
  from 2.1 s to 18 ms and `count(…//lemma[starts-with(., "pro")])` from 124 ms to 13 ms.
- `urdr-xq-plan`: `exact_scan` tells which expressions an index's hits stand for exactly, for
  the engine and the evaluator alike.
