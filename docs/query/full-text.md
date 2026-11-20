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

## The index (FT-02)

The inverted index files every word under the places it occurs, like the
index at the back of a book: for each search form, the *units* that hold
it and the word positions inside each, so phrases can be checked. It lives
in `urdr-fulltext` (`FullTextIndex`), in versioned B+trees, so it is
updated in the same transaction as the documents and each snapshot sees it
as it was when its data was committed. The byte layout is in
[`docs/storage/fulltext.md`](../storage/fulltext.md).

**Declaring an index.** A collection declares full-text indexes in the
catalog, like range indexes: `Catalog::create_fulltext_index` builds the
index over the documents already stored, and every later store, replace or
delete keeps it up to date. A `FullTextDef` says:

- `units`: the paths of the nodes to find and rank, such as `//entry` or
  `//sense/example`. Each matching node is one unit, ranked on its own.
- `inline`: elements whose text joins the word around it. Words break at
  every other element (decision `fulltext-inline-elements`).
  `FullTextDef::new` starts with TEI elements that often sit inside a
  word (`hi`, `emph`, `abbr`, `expan`, `ex`, `am`, `supplied`, `unclear`,
  `orig`, `reg`, `sic`, `corr`, `add`, `del`, `subst`, `restore`,
  `damage`, `g`, `c`, `choice`), in the TEI namespace or none (decision
  `fulltext-default-inline`).
- `skip`: elements left out, such as `note`.
- `choice` and `prefer`: elements whose children are alternative readings
  (TEI `choice`), and which reading to keep, most preferred first:
  `expan`, `reg`, `corr` by default, else the first child (decision
  `fulltext-choice-readings`).
- `language` for text without `xml:lang`, and `latin_rules` to turn the
  medieval Latin rules off.

The whole definition must fit in 640 bytes when stored (`MAX_DEF_BYTES`);
the defaults take about 300.

**Reading a unit.** Its text is cut into runs at the breaks above and
wherever `xml:lang` changes. Each run is analyzed with its own language's
analyzer, and positions continue across runs, so a phrase can span a
break. `FullTextHandle::read` gives the unit's text (runs joined by a
space) and its words with byte ranges, for snippets.

**Searching.** `FullTextIndex::search` takes an `FtQuery`:

- `Words("nebe")`: units with the word. Several words are a phrase:
  `Words("v nebi")` needs them next to each other, in order.
- `Prefix("neb")`: units with a word starting with it, at most
  `MAX_PREFIX_TERMS` (10,000) different words.
- `And`, `Or`, and `Not` inside `And` (`Not` alone has nothing to
  subtract from and is an error).

Query text is analyzed by every language's analyzer, and a unit matches
when any of their search forms does, so a Latin `caelum` in the query also
finds `celum` written in Latin text. Words longer than 100 bytes
(`MAX_TERM`) are cut, the same way when indexed and when searched.

**Ranking.** Hits come best first by BM25, the usual ranking of search
engines: a word counts more when it occurs more often in the unit (with
diminishing returns), less when the unit is long, and more when few units
have it. Parameters are k1 = 1.2 and b = 0.75; stop words found by a plain
word search score 0 (decision `fulltext-stop-words`), and a phrase scores
like a single rarer word. Ties keep document order.

**Snippets.** `snippet` cuts about `width` bytes of a unit's text around
its first matching word, starting at a word, and marks every matching word
in it (`FullTextHandle::highlight_terms` lists them for a query).

**Packing.** A new document's postings are kept in records of its own, so
loading documents in parallel never conflicts. Before compacting, the
server packs every word's postings of all documents into shared records
(decision `fulltext-shared-records`), which takes the dictionary's index
from 0.80× to 0.35× the XML. After that, two transactions that change
different documents with words in common may conflict, and one retries.

**Versions.** The index records `FOLD_VERSION`, `ANALYZER_VERSION` and
its layout version; when the catalog opens a database built with others,
it rebuilds every full-text index in one transaction.

**Not yet.** Queries reach the index from XQuery with FT-03
(`ft:search`, `ft:snippet`, and the planner using the index); lemmas
(FT-07) are not indexed yet; `lb`, `pb` and `cb` with `break="no"` do not
join words yet (FT-05).

**Tests.** `crates/urdr-fulltext/tests/units.rs` covers how a unit's text
is read. `crates/urdr-catalog/tests/fulltext.rs` checks under a property
test that every search equals a brute-force scan of the stored units after
random loads, replacements, deletes and aborts, for the current snapshot
and every older one; that the index survives a crash and is rebuilt when
its versions change; ranking and snippets; and postings that span many
records.
