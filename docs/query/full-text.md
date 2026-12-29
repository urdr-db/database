# Full-text search

Full-text search finds words inside running text: a word in a dictionary
example, a phrase in an edition. The track and its packages are in
[`docs/work-packages/full-text.md`](../work-packages/full-text.md). The
index is Urdr's own (decision 66), and queries reach it through functions
first (decision 67).

## Analysis (FT-01)

Before text is indexed or searched, an *analyzer* turns it into words in
one search form. A search finds a word when the query word has the same
form. The analyzers live in `urdr-fulltext-core`, module `analysis`, and
`urdr-fulltext` re-exports them.

**Steps.**

1. **Words.** Text is cut at Unicode word boundaries (UAX #29, the
   `unicode-segmentation` crate). Pieces with a letter or digit are words;
   spaces and punctuation are dropped. `Rakousko-Uhersko` gives two words;
   `1850`, `25,41` and `don't` give one each. Text made only of Latin
   letters, digits, spaces and common punctuation takes a faster path that
   applies the few rules such text needs; its tests check it cuts every
   such character as the crate does, so both give the same words.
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

**Lemmas (FT-07).** A `Lemmatizer` adds base forms (lemmas) next to each
word (`Token::lemmas`): `nebe` for `nebi` and `nebesa`. The built-in one,
`ListLemmatizer`, looks words up in Czech and Latin lists built from open
treebanks (decision `lemma-lists`; the lists, their sources and their
CC BY-SA 4.0 license are in `crates/urdr-fulltext-core/data/lemma/`). Each
list is put in the search form of its language, so the medieval Latin
rules turn `caelum` and its forms into `celum`. A word the list does not
have is guessed from its ending: it gets the two most common changes of
listed words with the same ending, and keeps itself as a lemma, since an
unknown word is often a name. `ListLemmatizer::from_lists` takes other
lists in the same format (`lemma<TAB>form form …` per line). Text in
other languages, and text without `xml:lang` when the default language is
"other", gets no lemmas. On the treebanks' own test parts, the lists give
the right lemma for 97.6% (Czech CAC) and 96.7% (Czech PUD) of words,
98.0% for Latin LLCT and 88.6% for Latin CIRCSE (classical Latin); the
tests in `crates/urdr-fulltext/tests/lemma.rs` hold them at 95% and 85%.

**Versions.** An index records `ANALYZER_VERSION` with
`urdr_collation::FOLD_VERSION` and rebuilds when either changes. Any
change that gives other terms for the same text bumps it, including a
change to the lemma lists.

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

Everything that needs no storage sits one layer down, in
`urdr-fulltext-core`: the analyzers, `FullTextDef`, reading units, query
matching (`search::combine`), BM25 ranking (`search::rank`) and snippets.
The index looks up the postings a query needs and hands them to the same
matching and ranking code, so a search ranks alike with or without an
index. The query engine depends only on `urdr-fulltext-core`, so it builds
without the storage engine (for WebAssembly, for one).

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
- `Wildcard("n?bi")`: units with a word fitting the pattern, `?` one
  character and `*` any number; `Fuzzy("vesmyr", edits)`: units with a
  word at most `edits` edits away (one character added, removed or
  changed), by default none up to 2 characters, 1 up to 5 and 2 above
  (`TermPattern::auto_edits`). Both stand for at most 10,000 different
  words (FT-04).
- `Near { parts, distance, ordered }`: units where one match of each part
  follows the one before with at most `distance` other words between, in
  the order given when `ordered` and in any order otherwise (at most
  `MAX_NEAR_PARTS`, 6, parts). Parts are words, phrases, prefixes,
  wildcards, fuzzy words, or `Or` of them. The matches counted are those
  of the first part that start such a run.

**Patterns.** A wildcard or fuzzy word is first expanded into the words of
the index that fit it, then looked up like a prefix's words. The
expansion walks the index's words in order without reading each one: the
pattern is a small automaton (`urdr_fulltext_core::pattern::TermPattern`),
and for each word found it says whether the word fits and the smallest
later word that could, so the walk seeks straight past runs of words that
cannot. A pattern starting with letters reads only words starting with
them; a leading `*` or `?` looks at every word, and a fuzzy word with 2
edits at several thousand places, so it costs a few tens of milliseconds
on a large dictionary. Searching units without an index expands the
pattern over their words the same way.

**Proximity.** Each part's matches are read with their positions, from
the smallest part on, each later part only in the units of the ones
before (as a phrase reads its words), and a run is found by taking, for
each match of the first part, the earliest match of the next part after
it.

Query text is analyzed by every language's analyzer, and a unit matches
when any of their search forms does, so a Latin `caelum` in the query also
finds `celum` written in Latin text. Words longer than 100 bytes
(`MAX_TERM`) are cut, the same way when indexed and when searched.

Each word's postings are read into two flat lists, its units in order
and all their positions, not into a list per unit: a common word such as
Czech `a` is in close to a million units of the 1 GB dictionary. A phrase
decodes its smallest word's records (fewest bytes) in full, and each
other word's only for the units the word before it has: records holding
none of them are skipped, and in the others the positions of units not
wanted are stepped over without being decoded. It then walks the units
of the last of those lists and seeks each other word's list forward to
the same unit (a step that doubles, then a binary search). So a rare
word next to a common one costs little more than the rare word.

Two common words one right after the other are also kept as one *pair
term* at the position of the first (decision `fulltext-common-pairs`): a
common word is a stop word of any language, whatever the language of the
text, so the index and a search pick the same pairs from the words alone.
A phrase is looked up by the pair term of each two common words next to
each other, overlapping in a run of three or more, and by its other words
alone, each at its offset in the phrase (`phrase_terms`). "a a" or
"k tomu" then reads one short list instead of the two longest in the
index. Pair terms start with U+0002, a character no word has, so they
sort before every word, and prefix, wildcard and fuzzy searches walk past
them; they do not count as words of their unit.

**Ranking.** Hits come best first by BM25, the usual ranking of search
engines: a word counts more when it occurs more often in the unit (with
diminishing returns), less when the unit is long, and more when few units
have it. Parameters are k1 = 1.2 and b = 0.75; stop words found by a plain
word search score 0 (decision `fulltext-stop-words`), and a phrase scores
like a single rarer word. Ties keep document order. Each posting carries
its unit's number of words (decision `fulltext-unit-lengths`), so the
hits are ranked from the postings alone, and only the labels of the hits
returned are read: `search` takes at most `limit`, `search_best(n)` the
best `n` with every hit that ties with the last of them, and
`search_best_by(n, rank)` the best `n` for a caller that puts documents
in its own order, ties broken in that order: only hits of the documents
`rank` places count, and only the labels of those `n` are read, however
many hits tie with the last of them. The engine asks for the hits the query can
use (its `limit`, or one more than the best few of decision
`best-hits-first`), ranking documents by path as the evaluator gets
them, and for all of them otherwise. A unit's label is found by reading
its document's `ft.units` records a few at a time, up to the unit.

**Snippets.** `snippet` cuts about `width` bytes of a unit's text around
its first matching word, starting at a word, and marks every matching word
in it (`FullTextHandle::highlight_terms` lists them for a query). Runs of
whitespace, such as the source's indentation, become one space, and the
width counts the text after that.

**Packing.** A new document's postings are kept in records of its own, so
loading documents in parallel never conflicts. Before compacting, the
server packs every word's postings of all documents into shared records
(decision `fulltext-shared-records`), which takes the dictionary's index
from 0.80× to 0.35× the XML. After that, two transactions that change
different documents with words in common may conflict, and one retries.

**Edits.** An update query changes only the postings of the units it
touches (decision `unit-numbers`): a unit keeps its number in the index
when others are put in or taken out.

**Versions.** The index records `FOLD_VERSION`, `ANALYZER_VERSION` and
its layout version; when the catalog opens a database built with others,
it rebuilds every full-text index in one transaction.

**Searching units directly.** `FullTextHandle::search_units` searches
units held in memory, read with `read_unit`, as `search` searches an index
holding exactly those units: same matches, same BM25 scores, same order.
`ft:search` uses it for nodes no index covers.

**Words across line and page breaks.** A TEI milestone with
`break="no"` (`lb`, `pb`, `cb`, `gb`, `milestone`, in the TEI namespace
or none) sits inside a word: `bene<lb break="no"/>dicite` is read as
`benedicite`. Whitespace around it is dropped, and so is one transcribed
line-end hyphen before it (`-`, `‐`, `¬`, `⸗` or `=`). Other milestones,
and `break="yes"` or `"maybe"`, break words like other elements
(decision `fulltext-word-breaks`).

**Not yet.** Lemmas (FT-07) are not indexed yet.

**Tests.** `crates/urdr-fulltext/tests/units.rs` covers how a unit's text
is read. `crates/urdr-catalog/tests/fulltext.rs` checks under a property
test that every search equals a brute-force scan of the stored units after
random loads, replacements, deletes and aborts, for the current snapshot
and every older one; that the index survives a crash and is rebuilt when
its versions change; ranking and snippets; and postings that span many
records.

## Search functions (FT-03)

Queries search full text with four functions (decisions
`fulltext-functions` and `fulltext-locations`) in namespace `urn:urdr:ft`, whose prefix `ft` every
query knows. They run in `urdr-xq-exec` (`fulltext.rs`); the query syntax
is read by `urdr_xq_functions::ft::parse_query`.

| Function | Returns |
| --- | --- |
| `ft:search($nodes as node()*, $query as xs:string)` | The nodes that match, best first by BM25, ties in document order, without duplicates |
| `ft:search($nodes, $query, $options as map(*))` | The same; option `limit` (a non-negative integer) keeps only the best so many, option `boost` (a map from names to factors) weighs units by name, and option `lemma` (a boolean) searches words by their lemmas, and option `language` (an `xml:lang` tag such as `cs`) is the language of text without `xml:lang` |
| `ft:score($node as node()?) as xs:double?` | The best score an `ft:search` of this query gave the node; 0 if none found it; empty for `()` |
| `ft:snippet($node as node()?, $query as xs:string)` | A `snippet` element (with the `page`, `column` and `line` of its first matching word, when the text marks them) with about 160 bytes of the node's text around its first matching word, whitespace runs made one space, every matching word in a `mark` element, `…` where text was left out; empty for `()` |
| `ft:snippet($node, $query, $options as map(*))` | The same; option `width` sets the size in bytes, and option `lemma` marks the words a search by lemma finds |
| `ft:locate($node as node()?, $query as xs:string)` | A `location` element for each word of the node that matches (each word `ft:snippet` would mark), in text order: the word as written, and attributes `page`, `column`, `line` and `word` (its number in the node, from 1) |
| `ft:locate($node, $query, $options as map(*))` | The same; option `lemma` finds the words a search by lemma finds |

**Folio and line (FT-05).** Hits say where they are in the source, as an
edition is cited "folio 47r, line 12" (decision `fulltext-locations`).
A word is on the page of the last TEI `pb` before it, in the column of
the last `cb` after that page, and on the line of the last `lb` after
that column; `milestone` with `unit="page"` (or `folio`, `leaf`),
`unit="column"` or `unit="line"` counts the same. Pages and columns are
named by their `n`. A line is named by its `n`, or else numbered by
counting the `lb` since the last page or column break, the first being
1, so an `lb` with `break="no"` starts a line too. `ft:snippet` puts
`page`, `column` and `line` on its `snippet` for its first matching word,
and `ft:locate` gives them for every matching word; an attribute is left
out when the text marks no such break. Finding where a node starts walks
the milestones of its document before it, so it costs more the further
into a long document the node is.

```xquery
for $p in ft:search(collection("ed/sermons")//p, '"in inferno"')
return ft:locate($p, '"in inferno"')
(: one per matching word: <location page="47r" word="…">in</location> … :)
```

```xquery
for $hit in ft:search(collection("dict/dict")//example, '"v nebi"', map { "limit": 20 })
return <hit score="{ ft:score($hit) }">{ ft:snippet($hit, '"v nebi"') }</hit>
```

**Units.** Each node of `$nodes` is one unit, read as a full-text index
reads its units (`read_unit`) with the default definition: the TEI inline
elements join words, TEI `choice` keeps the editor's reading, nothing is
skipped, and each part's language comes from the inherited `xml:lang`,
"other" without one. Attributes and text nodes are units too: their value.
Units are ranked among the nodes given, so the same node can score
differently in a different set.

**Query syntax.** A search-box syntax:

| Written | Finds units with |
| --- | --- |
| `nebe` | the word, in search form (accents and case folded) |
| `"v nebi"` | the words next to each other, in order |
| `neb*` | a word starting with `neb`; `*` only at the end of a word of letters and digits |
| `nebe země`, `nebe AND země` | both |
| `nebe OR ráj` | either |
| `nebe NOT země` | the first and not the second; `NOT` only inside `AND`, with a part to subtract from |
| `(nebe OR ráj) AND země` | grouping |
| `n?bi`, `ne*e`, `*bi` | a word fitting the pattern: `?` is one letter, `*` any number (FT-04) |
| `vesmyr~`, `vesmyr~1` | a word at most so many edits away (a letter added, left out or changed): `~` alone allows none for words up to 2 letters, 1 up to 5 letters and 2 above; `~0` to `~2` set it |
| `"nebe země"~5` | the words in this order, at most 5 other words between one and the next; `~0` is the phrase |
| `nebe NEAR/5 země` | both, at most 5 words apart, in either order; `NEAR` alone allows 10; `a NEAR/5 b NEAR/5 c` joins three |

`NOT` binds tightest, then `NEAR`, then `AND`, then `OR` (decision
`fulltext-search-syntax`). Operators are written in
capitals; `and`, `or` and `not` are words. A bare word with punctuation
inside, such as `Rakousko-Uhersko`, is a phrase of its words. Text with no
letter or digit is left out. A `?` or `*` inside a word makes it a
pattern, so a question typed with its `?` (`proč?`) searches for words one
letter longer. Parts of `NEAR` are words, phrases, prefixes, patterns,
fuzzy words, or `OR` of them in parentheses. An invalid query (unbalanced
quotes or parentheses, an operator without an operand, `NOT` alone or
inside `OR`, `NOT NOT`, a pattern with punctuation or no letter, `~` with
more than 2 edits, `"…"~` or `NEAR/` without a number, a run of `NEAR`
with different distances, `NEAR` joining `AND` or `NOT`, no word at all)
raises `urdr:FTQY0001`, as does a prefix or pattern matching more than
10,000 different words, or `NEAR` in any order with more than 6 parts.

**Boosts.** Option `boost` is a map from local names of the unit
elements (or attributes) to factors of 0 or more, which multiply the
scores of units with that name, so a headword hit can rank above an
example hit: `map { "boost": map { "lemma": 3 } }`. Hits are then put
best first again, ties in document order, before `limit` applies, and
`ft:score` gives the boosted score (decision `fulltext-boost-facets`).
When an index answers a search whose options may boost, it gives every
hit, not only the best few.

**Lemmas.** Option `lemma` set to `true()` searches each word, also in
phrases and in `NEAR`, by its lemmas: `nebe` finds `nebi`, `nebem` and
`nebesa`, and `"hvězda na nebe"` finds "Hvězdy na nebi" (FT-07, decision
`lemma-lists`). A query word stands for itself, its lemmas written as
words, and the words of the text whose lemmas are among its own. Only text
whose language has a list (Czech or Latin) is found by lemma; other text
finds the word itself. Prefixes, patterns and fuzzy words are not changed.

**Language.** Text takes its language from the inherited `xml:lang`, and
text without one from option `language` (an `xml:lang` tag such as `cs`,
`cze` or `la`; an unknown tag is "other"), or else from the index's
default language, or else is "other". So a dictionary without `xml:lang`
is searched by Czech lemmas with
`map { "lemma": true(), "language": "cs" }`. `ft:snippet` and
`ft:locate` take the option too. An index answers a search with option
`language` only when its default language is that language, so the hits
are those of a direct search (decision `lemma-lists`).

```xquery
ft:search(collection("dict/dict")//example, 'nebe', map { "lemma": true() })
```

An index answers such a search only when it files words under their
lemmas: `FullTextDef::lemmas` (`FullTextSpec::lemmas`), off unless asked
for (decision `lemma-lists`), since it adds a key for each lemma of each
word.
Otherwise the nodes are searched directly. Clients declare one with
`CreateFullTextIndex.lemmas` (protocol 1.14), the shell with the argument
`lemmas` of `\create-fulltext-index`.

**Facets.** Counting hits by a value, such as the part of speech of each
entry found, is grouping, which XQuery does itself (decision
`fulltext-boost-facets`):

```xquery
for $hit in ft:search(collection("dict/dict")//example, 'nebe')
group by $pos := $hit/ancestor::entry/@pos
order by count($hit) descending
return <facet pos="{ $pos }" hits="{ count($hit) }"/>
```

**Errors.** `$nodes` holding an atomic value, or `$query` that is not one
string, raise `err:XPTY0004`; so does an option of the wrong type.
A negative `limit`, `width` or boost raises `err:FORG0001`. Other option keys are
ignored, as Functions and Operators does for its options maps.

**With an index.** In the server, `ft:search` over paths that are unit
paths of a full-text index of the collection, from
`collection("db/c")` or `doc("db/c/d")`, with the query a literal or an
external variable, is answered by the index: only the documents with hits
are read, and `EXPLAIN` shows `FullTextScan #n fulltext-index <name>`
with the searched paths (see
[`evaluation.md`](evaluation.md#full-text-indexes)). Several paths are
written as a union from the same call:
`collection("db/c")//lemma | collection("db/c")//example`. An external
variable the request does not supply has its default's value when the
default is a literal; with any other default, the nodes are searched
directly. When the paths
are exactly the index's units, the hits and scores are those of searching
the same nodes directly, which a test checks. When they are some of its
units, only those units are found, but they are ranked among all the
index's units, and the same holds for `doc(...)` among the collection's
units. Units are read by the index's definition (its language, skipped
and inline elements), and `ft:snippet` reads the node with the default
definition. A collection with sub-collections the user may read is
searched directly, as is a path with a filter.

**Counting hits.** When an index-answered `ft:search` is only the
argument of `fn:count`, `fn:exists` or `fn:empty`, wherever the query
uses it, and its paths are all the index's units, no document is read:
the index's number of hits is the answer (with the `limit` option
applied). At 1 GB, counting the 68,000 hits of the phrase `"a a"` takes
about 0.35 s instead of 3.3 s. A query that also uses the hits, a
filter on them (`count(ft:search(...)[self::lemma])`) or part of the
units reads the documents as before. `EXPLAIN` shows the same plan.

**Without an index.** The nodes are searched directly
(`FullTextHandle::search_units`), so the answer is the same with or without
an index whose definition reads text as the default one does, only slower:
each node's text is read and analyzed, and a collection's documents are
read whole. This holds also when the index stops answering between
planning and reading, which are two jobs of the database's thread: a
document stored in batches defers its collection's indexes until its
entries are added, an index can be dropped, and a collection can get a
sub-collection, whose documents its index does not hold. The read checks
all of this again in its own snapshot; when no index answers the search
any more, it reads the documents whole and the nodes are searched directly
(production audit S0, which found queries failing with `FODC0002` here).

**Declaring an index.** `Session::create_fulltext_index` (Rust) declares
one, and so do clients, with the protocol message `CreateFullTextIndex`
(`DropFullTextIndex` drops one). The message carries the definition as
text, which `FullTextSpec::to_def` in `urdr-engine` reads: unit paths,
element names, language. `choice` and `prefer` keep their defaults.
`FullTextDef::check` refuses a unit path with an attribute step, since a
unit is an element.

**Tests.** `clients/typescript/live/fulltext.test.ts` is the scenario
suite: a client declares an index over the Haller fixture and checks the
hits, their order and the snippets for words, phrases, prefixes and the
operators, the limit, `EXPLAIN`, and the same hits after the index is
dropped. `crates/urdr-client/tests/client.rs` declares and drops one from
Rust. `crates/urdr-engine/tests/fulltext.rs` checks that the index
gives the hits and scores of a direct search, reads only the documents
with hits under a tight memory limit, counts hits without reading any
document, answers part of the units, one
document and external variables, and shows in `EXPLAIN`;
`crates/urdr-xq-plan/tests/fulltext.rs` covers which calls are
candidates. `crates/urdr-xq-exec/tests/fulltext.rs` covers words, phrases,
prefixes, operators, Latin rules, ranking, limits, scores, snippets,
locations, function items and errors;
`crates/urdr-engine/tests/lemma.rs` finds `nebesa` and `nebi` for
`nebe` in the Haller fixture through an index with lemmas, falls back to
a direct search without them, and finds Czech and Latin lemmas in the
sermon by `xml:lang`; `crates/urdr-fulltext/tests/phrases.rs` checks
under its property test that searches by lemma through the index find
what searching the units finds;
`crates/urdr-fulltext/tests/milestones.rs` checks folio, column and line
counting and finds the sermon's phrases across `quote` and `pb` with the
right folio; the query syntax has unit tests in
`urdr-xq-functions`; `crates/urdr-catalog/tests/fulltext.rs` checks under
its property test that searching the stored units directly gives the
index's hits and scores.

## W3C XQuery Full Text (FT-06)

The W3C Full Text syntax (`contains text`) has its own page: [xquery-full-text.md](xquery-full-text.md).
