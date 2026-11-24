# Full-text search

Full-text search finds words inside running text: a word in a glossary
example, a phrase in an edition, ranked best match first. It differs from
the [value index](indexes.md), which matches whole values.

## Declaring an index

A full-text index belongs to a collection. Declare it on Studio's index
screen (**Settings → Indexes**), with `\create-fulltext-index` in the shell
([reference](../shell.md#indexes-from-the-shell)), from a client, or
with the Rust API (`Session::create_fulltext_index` with a
`FullTextDef`). The server builds it for the documents already stored and
keeps it up to date as documents are stored, replaced and deleted. From
the TypeScript client:

```ts
await db.createFullTextIndex("library", "glossary", "entries", {
  units: ["//entry", "//example"],
  skip: ["note"],
  language: "en",
});
const hits = await db.queryJson(
  "ft:search(collection('library/glossary')//entry, '\"open sea\"') ! string(@key)",
); // ["harbour"]
await db.dropFullTextIndex("library", "glossary", "entries");
```

The Rust client has `create_fulltext_index` and `drop_fulltext_index`,
and both send the protocol messages `CreateFullTextIndex` and
`DropFullTextIndex`. Declaring or dropping an index needs `manage` on the
collection. A wrong definition fails with `urdr:INDX0001`, and a name the
collection already uses with `urdr:RES0002`.

Queries search with `ft:search` (below) whether or not an index covers the
nodes; with one, they read only the documents with hits. Counting the
hits (`count(ft:search(...))`) or asking whether there are any
(`exists`, `empty`) over all the index's units reads no document at all.

## How text becomes searchable words

Before text is indexed, and again when you search, an **analyzer** turns
it into words in one "search form". A search finds a word when both
sides end up with the same form. Think of it as filing every word under a
normalised spelling, the way a librarian files "MacDonald" and
"McDonald" together.

1. **Cut into words** at Unicode word boundaries. Punctuation and spaces
   go; `Austria-Hungary` is two words, `1850` and `don't` are one each.
2. **Fold**: accents removed, case ignored. `Café` becomes `cafe`.
3. **Spelling rules** for the language (Latin, below).
4. **Mark stop words** (below).

Each word keeps its position, so phrases can be checked, and its place in
the text, so search results can show a snippet with the words marked.

**Language** comes from the nearest `xml:lang` attribute: `cs`/`cze`/`ces`
for Czech, `la`/`lat` for Latin, `en`/`eng` for English. Text with another
language or none uses the index's default language. A unit can mix
languages; each part is analysed with its own rules.

## Options of a full-text index

| Option | Default | What it does |
| --- | --- | --- |
| `units` | (required) | Paths of the elements to find and rank, such as `//entry` or `//sense/example`: `/` and `//` steps with element names. Each match is one search result, ranked on its own. |
| `inline` | TEI inline elements, see below | Elements whose text joins the words around them. At every other element, a word ends. |
| `skip` | none | Elements left out entirely, such as `note`. |
| `choice` | TEI `choice` | Elements whose children are alternative readings of the same text. |
| `prefer` | `expan`, `reg`, `corr` | Which reading of a `choice` to index, most preferred first; else the first child. |
| `language` | other (no rules) | Language for text without `xml:lang`. |
| `latin_rules` | on | Medieval Latin spelling rules for Latin text. |
| `lemmas` | off | Also file each Czech and Latin word under its lemmas, so searches by lemma use the index. |

The whole definition must fit in 640 bytes; the defaults use about 300.

Over the protocol, element names are written `local` (no namespace),
`Q{uri}local`, `*:local` (any namespace), `Q{uri}*` or `*`. `inline` adds
to the default list unless `replaceInline` (`replace_inline`) is set;
`language` is `cs`, `la`, `en` or empty; `noLatinRules` turns the Latin
rules off; `lemmas` turns lemmas on (protocol 1.14). `choice` and `prefer` keep their defaults there.

### Inline elements

Why this matters: in `<w>Pra<hi>g</hi>ue</w>`, the `hi` sits *inside* a
word. If Urdr broke words at every element, it would index `Pra`, `g`,
`ue` and nobody could find "Prague". But in
`<term>maison</term><gloss>house</gloss>`, the elements *separate* words,
and joining them would index one word, `maisonhouse`. So words break at every element
except those listed as inline (decision `fulltext-inline-elements`).

The default list holds TEI elements that often sit inside a word: `hi`,
`emph`, `abbr`, `expan`, `ex`, `am`, `supplied`, `unclear`, `orig`, `reg`,
`sic`, `corr`, `add`, `del`, `subst`, `restore`, `damage`, `g`, `c`,
`choice`, in the TEI namespace or no namespace (decision
`fulltext-default-inline`). Add your own project's in-word elements; remove
one that your data uses between words.

### TEI `choice` readings

`<choice><abbr>Dns</abbr><expan>Dominus</expan></choice>` holds two
readings of one word. Indexing both would count the word twice and break
phrases, so one reading is kept: the first of `prefer` present, by default
the editor's (`expan`, `reg`, `corr`), else the first child (decision
`fulltext-choice-readings`).

### Latin spelling rules

Medieval scribes spelled the same word many ways. With `latin_rules` on
(the default, decision `medieval-latin-rules`), Latin text is normalised so
variants find each other:

| Rule | Brings together |
| --- | --- |
| `ae`, `oe` → `e` | `caelum`, `coelum`, `celum` |
| `j` → `i` | `Jesus`, `Iesus` |
| `v` → `u` | `invidia`, `inuidia` |
| `y` → `i` | `hymnus`, `himnus` |
| `ti` → `ci` before a vowel | `ratio`, `racio` (but `tibi` stays apart from `cibi`) |

Turn it off for a classical edition where these spellings must stay apart.
Changing it means the index files words differently, so it is rebuilt.

### Stop words

Stop words are the most common words of a language: Czech `a`, `v`, `se`;
Latin `et`, `in`; English `the`, `of`. Urdr **keeps** them in the index and
only ignores them when ranking a plain word search (decision
`fulltext-stop-words`). Dropping them would make the index about a quarter
smaller, but the phrase "of the sea" would then also match "sea" alone. The
lists are fixed for now (`crates/urdr-fulltext-core/src/analysis/stop.rs`);
words that are also real terms, such as Czech `byt` ("flat"), are left off.

Phrases made only of such words, such as "a a" or "k tomu", would read the
longest lists in the index. So the index also keeps each two common words
that stand next to each other as one entry, and such a phrase reads that
much shorter entry instead (decision `fulltext-common-pairs`). This makes
the index a little larger; answers and ranking stay the same.

### Lemmas

A lemma is a word's dictionary form: `nebe` for `nebi` and `nebesa`. With
`map { "lemma": true() }`, `ft:search` finds every form of each word of the
query, in Czech and Latin text (work package FT-07, decision
`lemma-lists`). The lemmas come from word lists built from open treebanks
(CC BY-SA 4.0); a word the lists lack is guessed from its ending. Text
without `xml:lang` takes its language from the option `language`
(`map { "lemma": true(), "language": "cs" }`) or the index's default
language.

An index answers lemma searches only when declared with `lemmas` on. It is
off by default, because it adds a key for each lemma of each word; without
it, lemma searches read the nodes one by one.

## Searching and ranking

- A word, or several words as a **phrase** (next to each other, in order).
- A **prefix**: words starting with `harb` (at most 10,000 different words).
- **And**, **Or**, and **Not** inside And.

The query text is analysed with every language's rules, so a Latin
`caelum` also finds `celum`. Results are ranked with **BM25**, the standard
ranking of search engines: a word counts more when it appears more often
in a result (with diminishing returns), less when the result is long, and
more when few results contain it. Parameters are k1 = 1.2, b = 0.75.

## Searching from a query

```xquery
for $hit in ft:search(collection("library/glossary")//example, 'sea NOT storm', map { "limit": 20 })
return <hit score="{ ft:score($hit) }">{ ft:snippet($hit, 'sea NOT storm') }</hit>
```

- `ft:search(nodes, query)` gives back the nodes that match, best first.
  Coming from eXist-db: instead of filtering each node with
  `//lemma[ft:query(., $q)]`, give all of them to one call,
  `ft:search(//lemma, $q)`. Urdr has no `ft:query`.
  Each node is ranked on its own. `map { "limit": 20 }` keeps the best 20.
- `ft:score(node)` is the score the search gave it (0 if it found
  nothing there).
- `ft:snippet(node, query)` gives a `<snippet>` of about 160 bytes of the
  node's text around the first match, with the matching words in
  `<mark>`. `map { "width": 300 }` makes it longer.

The query is written like in a search box:

| Write | To find |
| --- | --- |
| `sea` | the word, ignoring accents and case |
| `"open sea"` | the words next to each other |
| `harb*` | words starting with `harb` |
| `sea storm` | both words (same as `sea AND storm`) |
| `sea OR ocean` | either word |
| `sea NOT storm` | the first without the second |
| `(sea OR ocean) storm` | grouping |

`AND`, `OR` and `NOT` must be in capitals. A query Urdr cannot read fails
with `urdr:FTQY0001`, which says what is wrong.

**Using the index.** The search is fast when a full-text index answers it:
search the index's units from `collection(...)` or `doc(...)`, and write
the query as a string or pass it as an external variable (a default
written as a string, `declare variable $q external := 'sea';`, works
too). For an index whose units are `//term` and `//example`:

```xquery
ft:search(collection("library/glossary")//term | collection("library/glossary")//example, '"open sea"')
```

Searching only `//example` uses the index too. Without an index, or for
other nodes (`//entry`, or `//example[1]`), Urdr reads every document and
searches the nodes one by one: same results, but slow, and a big
collection may not fit in the query's memory limit. `EXPLAIN` shows
`FullTextScan ... fulltext-index <name>` when the index is used.

Two more things keep the index out of a search. A collection that has
sub-collections is searched without its index, so keep a corpus you
search as a whole in one collection, or search each sub-collection on
its own. And the filter form, `//example[ft:search(., 'sea')]`, gives
the same answer as `ft:search(collection(...)//example, 'sea')` but
checks each node one by one. In a TEI corpus, write the units with
their namespace, as `//Q{http://www.tei-c.org/ns/1.0}p`: a plain `//p`
covers only `p` in no namespace. The
[full-text tutorial](tutorials/full-text-search.md#5-make-it-fast-with-an-index)
shows all of this on a small corpus.

## Disk space

Each new document's words are first stored in records of its own, so
parallel loads never block each other. Before compaction they are packed
into records shared by all documents (decision `fulltext-shared-records`),
which took the dictionary benchmark's full-text index from 0.80 to 0.35
times the size of the XML. See [Compaction](compaction.md).

Full reference: [`docs/query/full-text.md`](../query/full-text.md).
