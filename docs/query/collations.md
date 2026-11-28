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
| `alternate` | `non-ignorable`, `shifted`, `blanked` | `shifted` ignores spaces and punctuation at the first three levels; `blanked` ignores them at every level (it is `shifted` with a quaternary strength lowered to tertiary). |
| `maxVariable` | `space`, `punct`, `symbol`, `currency` | What `shifted` ignores. |
| `caseLevel`, `caseFirst`, `numeric` | as in the spec | `numeric=yes` sorts `a2` before `a10`. |
| `normalization` | `yes`, `no` | Input is always normalized, which is correct for both. |
| `backwards` | `yes`, `no` | `yes` compares accents from the end of the string, as in Canadian French. Supported for the root order, English and French (it is CLDR's `fr-CA` tailoring); for other languages it is unsupported. |
| `reorder`, `version` | | Not supported. |
| `fallback` | `yes` (default), `no` | With `yes`, unsupported parameters are ignored; with `no`, they raise `err:FOCH0002`. |

Unknown URIs raise `err:FOCH0002`.

A numeric UCA collation (`numeric=yes`) compares a run of digits as one
number, so it cannot match parts of strings: `fn:contains`,
`fn:starts-with`, `fn:ends-with`, `fn:substring-before` and
`fn:substring-after` raise `err:FOCH0004` with it
(`Collation::supports_collation_units`).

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
`deep-equal` compares strings and the string values of text, comment
and processing instruction nodes under the collation, and the typed
values of attributes and of elements with simple content (untyped values
as strings, under the collation). Two elements are deep-equal only when
their types have the same content variety (simple, empty, element-only,
or mixed as for untyped elements), so a validated `xs:integer` element
never equals an untyped one.
`collation-key` returns the collation's sort key as `xs:base64Binary`.

`distinct-values` with the codepoint collation looks each value up in a
table of the values it has kept, by map key, so its time grows with the
number of values: a decimal or integer beside a float or double, and a
date or time with a timezone beside one without, are equal without being
the same map key and are still compared one with another. With any other
collation each value is compared with every distinct value kept so far,
which takes time in the square of their number.

A collation URI that is relative (`collation/codepoint`) is resolved
against the static base URI, in the prolog, in `order by` and `group by`,
and in function arguments. A host can set the default collation for a
query without a prolog (an XPath expression) with
`StaticContext::default_collation` and `LowerOptions::default_collation`.

`declare default collation` is for the module it is written in (XQuery
3.1, section 4.4). A library module that declares one uses it in its own
functions and variables, whatever the importing query declares, and a
library that declares none has the host's default, or the codepoint
collation, not the importing query's.

The pragma `urdr:default-collation` sets the default collation of one
expression: `(# urdr:default-collation
http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive
#) { $a eq $b }`. Value and general comparisons, the string functions
called without a collation, `order by`, `group by` and
`default-collation()` inside it use that collation; a function called
inside it keeps the default collation of its own body, and an inline
function written inside it keeps the pragma's wherever it is called. A URI Urdr does not
know is `XQST0038`. XSLT uses it for an element whose
`[xsl:]default-collation` is not the codepoint collation (XSLT 3.0, section
3.7.2).

### Collations a host defines

A host can offer a collation under its own URI: it lists the URI in
`StaticContext::collations` and maps it to a URI Urdr knows in
`LowerOptions::collations`, as `(uri, known)` pairs. The plan carries the
pairs to the evaluator, so the URI works everywhere a collation URI does
(the prolog, `order by`, `group by`, function arguments), and
`default-collation()` returns the host's URI. Two collations are equal
only if their URIs are, so the host's collation is not equal to the one it
maps to. The value index does not answer comparisons under a host's
collation; those queries read the documents. The QT3 runner maps the
suite's `caseblind` collation to
`http://www.w3.org/2013/collation/UCA?strength=secondary`, which ignores
case.

### Finding one string in another

`contains`, `starts-with`, `ends-with`, `substring-before` and
`substring-after` work with every collation. Under a collation,
"contains" means that some stretch of the text *compares equal* to the
search string: with `strength=primary`, `"Le Café"` contains `"CAFE"`.
The stretch need not have as many characters as the search string (`æ`
can equal `ae`, and characters the collation ignores, such as hyphens with
`alternate=shifted`, can sit anywhere in it).

For the UCA collations, `Collation::find` tries each starting point from
the left and, from there, each end point from the shortest up, and takes
the first stretch that compares equal (the *minimal match*). A match never
starts on an ignored character and never starts or ends inside a combining
sequence, so under `strength=tertiary` the `e` of a decomposed `é` (`e`
followed by U+0301) does not match `e`. Each attempt is a full comparison,
so the cost grows with the length of the text times the length of the
search string; two rules prune it (a stretch that already compares greater
cannot become equal by growing, and a stretch holds at most four
characters per character of the search string, plus four). The codepoint
and HTML-case-insensitive collations use plain substring search; the fold
collation searches the folded forms, as the value index does.

## Unicode normalization

`normalize-unicode` supports `NFC` (the default), `NFD`, `NFKC`, `NFKD`
and `FULLY-NORMALIZED` (NFC, with a space put in front of a string that
starts with a composing character), ignoring case and surrounding spaces.
Any other form raises `err:FOCH0003`. The data is ICU4X's, so the Unicode
version is the one ICU4X ships (`urdr_collation::UNICODE_VERSION`, 18.0
for ICU4X 2.4).

The value index answers `=` and `starts-with` under the fold collation
with its folded keys, so `starts-with(lemma, "vse", "urn:urdr:collation:fold")`
on a collection reads only the documents with hits (decision
`fold-collation`).
