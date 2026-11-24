# Track: full-text search

Full-text search finds words inside running text: a word in a dictionary example, a phrase in an edition, two words near each other, a misspelled or accent-free form. The path and range indexes of P1-14 answer "which `lemma` equals `vesmír`"; the full-text index answers "which `example` contains *nebe* near *země*". Both the dictionary and the edition projects rely on it.

This track runs across phases. Its first part is in Phase 1, because the dictionary gate in `docs/benchmarks.md` already includes a full-text row ("phrase in lemmas and examples, top 20 with snippets, under 50 ms").

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| FT-D1 | What the full-text index is built on | Decided (decision 66): Urdr's own inverted index in B+trees on the buffer manager, versioned and logged like all other data; ranking and fuzzy matching built on it, reusing analysis and automaton crates where they fit |
| FT-D2 | How queries ask for full text | Decided (decision 67): a function API first (`ft:search` and friends), the W3C XQuery Full Text syntax later on the same engine |
| FT-D3 | When the first part ships | Decided (decision 68): basic search (FT-01 to FT-03) in Phase 1, the rest in Phases 2 and 3 |

Settled earlier and binding here: analyzers per inherited `xml:lang` with Czech, Latin and English first; accent- and case-folding as in decision 43; Rust lemmatizer with pluggable word lists (decision 21); lemma search on headwords in Phase 2 and lemmatized full text in Phase 3 (decision 22); index rules match on namespace URI and local name (invariant 22); indexes change in the same transaction as the data (invariant 9).

## Scope

- **Index definitions** per collection: which elements become searchable units (for example each `entry`, each `example`, each TEI `p`), which descendants to skip (for example `usg`, `note`), the analyzer, and whether milestones such as `pb` split units.
- **Analysis:** tokenizing, folding, stop words per language, configurable normalization rules (for example medieval Latin `e`/`ae`, `ci`/`ti`, `y`/`i`), later lemmas.
- **Matching:** terms, phrases, prefix and wildcard, proximity (words within N of each other, in order or not), boolean and, or and not, fuzzy matching by edit distance.
- **Ranking and display:** BM25 scores, top-N without reading every hit, snippets with highlighted matches, and the node each hit belongs to so results can be returned as XML or JSON.
- **Not in scope:** stored non-XML text formats; search across databases.

## Packages

### FT-01 Analyzers
- **Crate:** `urdr-fulltext` (module `analysis`). **Phase 1.**
- **Do:** tokenizer for Unicode word boundaries; folding through `urdr-collation`; stop-word lists for Czech, Latin and English; per-collection normalization rules; analyzer choice by inherited `xml:lang`; a plug-in point for the lemmatizer of FT-07.
- **Done when:** golden tests over both fixtures give the expected tokens per language; folding matches `urdr-collation` folded keys under a property test; medieval Latin rules make `caelum` match `celum`.

### FT-02 Inverted index
- **Crate:** `urdr-fulltext`. **Depends on:** FT-01. **Phase 1.**
- **Do:** postings with positions per searchable unit in B+trees on `urdr-bufmgr` (decision 66), under the same undo chains, WAL and garbage collection as other data; term dictionary with prefix lookup; statistics for scoring; updated in the same transaction as the data and visible per snapshot; online build for existing collections; part of the index rules offered to `urdr-xq-plan`.
- **Done when:** a property test shows search results equal a brute-force scan of the data after random loads, edits and deletes, under concurrent snapshots; crash and simulation suites show the index never disagrees with committed data; the full-text row of the dictionary gate meets its target on the 1 GB data set.

### FT-03 Search functions
- **Crate:** `urdr-xq-functions` (module `ft`). **Depends on:** FT-02, P1-03. **Phase 1.**
- **Do:** `ft:search($nodes, $query, $options)` returning matching units in score order, `ft:score`, `ft:snippet` with highlighting, and a small query syntax for terms, phrases, prefixes, `AND`, `OR` and `NOT`; the planner uses the index whenever `$nodes` is a path the index covers, and `EXPLAIN` shows it.
- **Done when:** a scenario suite of dictionary and edition searches through the TypeScript client returns the expected hits and snippets; every query in the dictionary workload that uses full text shows the index in `EXPLAIN`.

### FT-04 Proximity, fuzzy and wildcards
- **Crate:** `urdr-fulltext`, `urdr-xq-functions`. **Depends on:** FT-03. **Phase 2.**
- **Do:** proximity in and out of order, edit-distance fuzzy terms, wildcards inside words, per-field boosts, result facets by element or attribute value.
- **Done when:** scenario tests for each operator pass; fuzzy search for `vesmyr` finds `vesmír`; a 1 GB benchmark row for proximity and fuzzy queries is added and green.
- **Decided (24 Nov 2026):** before a public 1.0 (decision `fulltext-scope-1-0`); written `"a b"~5`, `a NEAR/5 b`, `?`, `*` and `~` in the search-box syntax (decision `fulltext-search-syntax`); boosts as a `boost` option by element name, facets as a documented `group by` recipe rather than a function (decision `fulltext-boost-facets`).

### FT-05 Milestones and edition text
- **Crate:** `urdr-fulltext`. **Depends on:** FT-02. **Phase 2.**
- **Do:** searchable units that cross element boundaries in mixed content; hits reported with the enclosing milestone (`pb`, `lb`, `cb`, `milestone`), so a hit says "folio 47r, line 12".
- **Done when:** sermon-edition tests find phrases that span `quote` and `pb` boundaries and report the right folio.
- **Decided (24 Nov 2026):** `ft:snippet` carries `page`, `column` and `line`, and `ft:locate` lists every matching word (decision `fulltext-locations`); `break="no"` joins words (decision `fulltext-word-breaks`).

### FT-06 W3C XQuery Full Text
- **Crates:** `urdr-xq-syntax`, `urdr-xq-analyze`, `urdr-xq-exec`. **Depends on:** FT-04. **Phase 3.**
- **Do:** the `contains text` grammar and its options (stemming, wildcards, distance, window, ordered, weight, scores) as the optional feature "Full Text", tagged as XQuery Full Text 3.0, evaluated on the same index.
- **Done when:** the W3C Full Text test suite (FTTS) passes at 85%+ of applicable tests; the handshake reports the feature (invariant 12).
- **Decided (24 Nov 2026):** before a public 1.0, beside the search-box syntax on the same machinery; thesauri and stop-word lists are stored documents found by URI (decision `xqft-resources`); the score never counts unsupported-feature errors (decision `xqft-scoring`); English stemming with `rust-stemmers` (decision `english-stemming`).

### FT-07 Lemmatized search
- **Crate:** `urdr-fulltext` (module `lemma`). **Depends on:** FT-01. **Phase 2 for headwords, Phase 3 for running text** (decision 22).
- **Do:** the Rust lemmatizer with pluggable word lists from decision 21; lemma keys next to word forms in the index; `ft:search` option `lemma: true`.
- **Done when:** Czech and Latin test lists give the expected lemmas at 95%+; searching `nebe` finds `nebesa` and `nebi` in the fixtures.
- **Decided (24 Nov 2026):** running text as well as headwords before a public 1.0 (decision `fulltext-scope-1-0`); word lists from UD Czech-CAC and Latin-LLCT, CC BY-SA, with ending rules; lemma keys only in indexes that turn them on (decision `lemma-lists`).
