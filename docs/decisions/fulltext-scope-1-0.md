# Full text FT-04 to FT-07 before a public 1.0

Taken on 24 Nov 2026 by Martin, with the list of what blocks a public 1.0.

All of the full-text track's remaining packages are in scope for the
public release, not spread over Phases 2 and 3:

- FT-04: proximity, fuzzy words and wildcards (decision
  `fulltext-search-syntax`), a `boost` option, and facets as a recipe
  (decision `fulltext-boost-facets`);
- FT-05: folio and line for each hit (decision `fulltext-locations`) and
  words joined across `break="no"` (decision `fulltext-word-breaks`);
- FT-06: W3C XQuery and XPath Full Text 3.0, scored on the W3C test suite
  at 85% or more (decisions `xqft-resources`, `xqft-scoring`,
  `english-stemming`);
- FT-07: lemmatized search for Czech and Latin, in running text as well
  as headwords (decision `lemma-lists`).

This updates decision 68 (proximity, fuzzy and milestones in Phase 2,
W3C Full Text and lemmatized running text in Phase 3) and decision 22
(lemmatized full-text search in Phase 3). The search-box functions and
`contains text` share one engine in `urdr-fulltext-core`: FT-04 and FT-07
build the shared parts (term expansion, positions, lemmas) and FT-06 sits
on top of them.
