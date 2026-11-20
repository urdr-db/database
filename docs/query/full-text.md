# Full-text search

Full-text search finds words inside running text: a word in a dictionary
example, a phrase in an edition. The track and its packages are in
[`docs/work-packages/full-text.md`](../work-packages/full-text.md). The
index is Urdr's own (decision 66), and queries reach it through functions
first (decision 67).

## Analysis (FT-01)

Before text is indexed or searched, an *analyzer* turns it into words in
one search form. A search finds a word when the query word has the same
form. The analyzers live in `urdr-fulltext`, module `analysis`.

**Steps.**

1. **Words.** Text is cut at Unicode word boundaries (UAX #29, the
   `unicode-segmentation` crate). Pieces with a letter or digit are words;
   spaces and punctuation are dropped. `Rakousko-Uhersko` gives two words;
   `1850`, `25,41` and `don't` give one each.
2. **Folding** with `urdr_collation::fold` (decision 43): accents removed,
   case folded. `Země` becomes `zeme`. Without spelling rules a word's
   search form is exactly its folded key, the same key the value index
   uses.
3. **Spelling rules** per language, applied to the folded word until it
   stops changing. A rule is written `from>to`, or `from>to/_V` to apply
   only before a vowel (`a e i o u y j v`); `h>` deletes `h`. For Latin
   the medieval rules are on by default, and a collection can turn them
   off (decision `medieval-latin-rules`):

   | Rule | Brings together |
   | --- | --- |
   | `ae>e`, `oe>e` | `caelum`, `coelum`, `celum` |
   | `j>i` | `Jesus`, `Iesus` |
   | `v>u` | `invidia`, `inuidia` |
   | `y>i` | `hymnus`, `himnus` |
   | `ti>ci/_V` | `ratio`, `racio` (but `tibi` stays apart from `cibi`) |

4. **Stop words** of Czech, Latin and English (`a`, `v`, `se`; `et`, `in`;
   `the`, `of`) are marked, not dropped: they stay in the index so phrases
   such as "v nebi" match exactly, and searches ignore them when ranking
   plain word searches (decision `fulltext-stop-words`). The lists are in
   `analysis/stop.rs`; words that are also meaningful terms (Czech `byt`)
   are left out.

Each word keeps its *position*, the number of words before it in its unit
(stop words included), for phrase matching, and its byte range in the
text, for snippets. `Analyzer::analyze_into` continues the numbering
across the text nodes of one unit.

**Languages.** The analyzer is chosen by the inherited `xml:lang`: its
primary subtag as a two- or three-letter code (`cs`, `cze`, `ces`; `la`,
`lat`; `en`, `eng`), in any case. Other languages, and text without
`xml:lang`, use the collection's default language, which is "other"
(words and folding only) unless set. `AnalysisConfig` holds a collection's
analyzers.

**Lemmas.** A `Lemmatizer` can add base forms next to each word
(`Token::lemmas`), the plug-in point for FT-07. There is none yet.

**Versions.** An index records `ANALYZER_VERSION` with
`urdr_collation::FOLD_VERSION` and rebuilds when either changes. Any
change that gives other terms for the same text bumps it.

**Tests.** `crates/urdr-fulltext/tests/golden.rs` pins the words of both
fixtures per language (the edition's Czech, Latin and English parts, and
the dictionary as Czech), and checks that the edition's `celum` is found
as `caelum`. `tests/fold.rs` checks under a property test that, without
rules, every term is the folded key of its word, that folding the input
first changes nothing, and that Latin search forms are stable. Unit tests
cover language tags, rules, stop words and the lemmatizer hook.
