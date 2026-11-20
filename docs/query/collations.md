# Collations (`urdr-collation`, P1-06)

**What a collation is.** A collation is the rule for comparing text: whether
`é` equals `e`, whether `Z` comes before `a`, and where `ch` goes. In Czech,
`ch` is one letter that comes after `h`, so `chata` sorts after `hrad`; most
other languages sort it under `c`. Queries name a collation by URI.

## Supported collations

| URI | What it does |
| --- | --- |
| `http://www.w3.org/2005/xpath-functions/collation/codepoint` | Compares characters by their Unicode numbers. The default. |
| `http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive` | Code point order, with `A`-`Z` treated as `a`-`z`. |
| `urn:urdr:collation:fold` | Equal when the folds (below) are equal: ignores accents, case and compatibility forms. Orders by the fold. |
| `http://www.w3.org/2013/collation/UCA?…` | The Unicode Collation Algorithm on ICU4X, with the parameters below. |

UCA parameters (Functions and Operators 3.1, section 5.3.3), separated by
`;`:

| Parameter | Values | Notes |
| --- | --- | --- |
| `lang` | BCP 47 tag | `cs` gives the Czech tailoring. Unknown languages use the root order. |
| `strength` | `primary`/`1` … `identical`/`5` | `primary` ignores accents and case, `secondary` ignores case. |
| `alternate` | `non-ignorable`, `shifted`, `blanked` | `shifted` ignores spaces and punctuation; `blanked` falls back to `shifted`. |
| `maxVariable` | `space`, `punct`, `symbol`, `currency` | What `shifted` ignores. |
| `caseLevel`, `caseFirst`, `numeric` | as in the spec | `numeric=yes` sorts `a2` before `a10`. |
| `normalization` | `yes`, `no` | Input is always normalized, which is correct for both. |
| `backwards`, `reorder`, `version` | | Not supported. |
| `fallback` | `yes` (default), `no` | With `yes`, unsupported parameters are ignored; with `no`, they raise `err:FOCH0002`. |

Unknown URIs raise `err:FOCH0002`.

## Sort keys

`Collation::sort_key` turns a string into bytes that compare, byte by byte,
the way the collation compares the strings. Indexes store these so an ordered
lookup needs no collation at search time. A property test checks
`sort_key(a).cmp(sort_key(b)) == compare(a, b)` for many collations and
random strings.

UCA sort keys come from ICU4X data and can change when it is upgraded.
Indexes store `SORT_KEY_VERSION` with their keys and rebuild when it
changes; a golden test pins sample keys so an upgrade that changes them
fails until the version is bumped.

## Folded keys for search

`fold` makes a simplified, readable copy of a string for matching: accents
removed, case folded, compatibility forms (ligatures, full-width letters)
expanded. `VESMÍR`, `vesmír` and `vesmir` all fold to `vesmir`, and
`všemír` folds to `vsemir`. The value index (P1-14b) files each node under
its folded key, keeps the exact value beside it, and folds the search input
the same way. `fold_prefix` gives the folded key that every value starting
with an exact prefix begins with, for exact prefix search.

The fold ignores language rules on purpose (decision 43). Czech collation treats `č`, `ř`,
`š` and `ž` as separate letters, so a Czech primary-strength comparison would
keep `všemír` and `vsemir` apart; the fold does not. Punctuation and spaces
are kept, so `e-mail` and `email` differ. Stored folded keys carry
`FOLD_VERSION`.

## In queries (P1-34 b)

`=`, `eq` and the other comparisons, `order by`, `group by`, `fn:compare`,
`fn:sort`, `distinct-values`, `index-of`, `min` and `max` use the default
collation (`declare default collation`) or the one named in the query.
`contains`, `starts-with` and `ends-with` take the codepoint,
HTML-case-insensitive and fold collations; a UCA collation raises
`err:FOCH0004`, since UCA has no notion of substring that matches its
notion of equal.

The value index answers `=` and `starts-with` under the fold collation
with its folded keys, so `starts-with(lemma, "vse", "urn:urdr:collation:fold")`
on a collection reads only the documents with hits (decision
`fold-collation`).

## Still to come

- The QT3 collation test sets (P1-05d).
- `substring-before`, `substring-after` and `deep-equal` with collations
  other than the codepoint collation (`urdr:NIMP0001` today).
