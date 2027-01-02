# XQuery Full Text

XQuery and XPath Full Text 3.0 writes word search into the query language itself (FT-06, track [`docs/work-packages/full-text.md`](../work-packages/full-text.md)). Where `ft:search` takes a search-box string, Full Text has its own grammar after `contains text`:

```xquery
//book[title contains text "dog" ftand "cat" window 5 words using stemming]
```

The test suite is the W3C Full Text test suite ([`docs/testing/xqftts.md`](../testing/xqftts.md)).

## Syntax

None of the Full Text syntax is a valid XQuery 3.1 expression, so it is always on: `a contains text "b"` was a syntax error before. The syntax tree is in `urdr-xq-syntax` (module `ft`, re-exported from `ast`); its types are generic over the expression type, so the planner reuses them with operators.

| Syntax | Meaning |
| --- | --- |
| `E contains text S` | True if some item of `E` matches the selection `S`. It binds tighter than comparisons and looser than `\|\|`. |
| `E contains text S without content I` | The text of nodes in `I` is left out of `E`'s items. |
| `"w"`, `{ expr }` | Words or a phrase; `any`, `any word`, `all`, `all words`, `phrase` say how several combine. |
| `… occurs exactly 2 times` (`at least`, `at most`, `from … to`) | How often the words must occur. |
| `ftand`, `ftor`, `ftnot`, `not in` | Combine selections. `A not in B` (mild not) keeps matches of `A` that are not part of a match of `B`. |
| `ordered`, `window N words`, `distance at most N words` (also `sentences`, `paragraphs`), `same sentence`, `different paragraph`, `at start`, `at end`, `entire content` | Positional filters, after a selection, applied in order. |
| `using stemming`, `case sensitive`, `diacritics insensitive`, `lowercase`, `wildcards`, `language "cs"`, `thesaurus at "uri"`, `stop words at "uri"`, `option p:name "value"` and their `no` forms | Match options, after a selection. |
| `weight { E }` | The selection's weight in scoring. |
| `(# p:pragma #) { S }` | An extension selection. |
| `for $x score $s in E`, `let score $s := E` | Score variables. A `for` or `let` clause with several bindings is a series of clauses, so a binding with a score variable becomes a clause of its own (`Clause::ForScore`, `Clause::LetScore`). |
| `declare ft-option using …;` | The module's default match options. |

## Static rules

`urdr-xq-analyze` resolves the names inside selections (variables in enclosed expressions, pragma and extension option names) and checks:

- One set of match options names each option group once (`FTST0019`): `using stemming using no stemming` is an error, `("a" using stemming) using no stemming` is not.
- An extension option name needs a prefix (`XPST0081`). An extension selection with empty braces raises `XQST0079`, as no pragma is recognized.
- A `for` binding's variable, positional variable and score variable differ (`XQST0089`).
- `declare ft-option` options apply around every `contains text` selection of the module, as if each were written `(S) using …`; options in the selection override them. A later declaration overrides an earlier one, group by group.

Urdr offers every optional part of Full Text, so it never raises the errors by which an implementation says it lacks one (`FTST0001` to `FTST0007`, `FTST0010` to `FTST0015`).

## Evaluation

`urdr-xq-plan` keeps a selection in its syntax-tree shape with the expressions inside lowered (`OpKind::FtContains`); `let score` becomes `OpKind::FtScore` and `for … score` a score variable on the `for` clause. `urdr-xq-exec` evaluates the expressions inside a selection with the focus of the `contains text` expression, then matches it against each item with `urdr_fulltext_core::xqft`, which follows the specification's formal semantics (the *AllMatches* model) function by function. Nothing uses an index yet: each item's text is read and searched directly.

**Text.** Words are cut at Unicode word boundaries (UAX #29), as the analyzers do. A sentence ends at `.`, `!` or `?` (and their full-width and other script forms). Markup inside running text does not split words or paragraphs: an element whose parent also has text of its own (mixed content, such as `<b>p</b>rototypes` inside a `<p>`) is read as part of that text. Every other element start or end is a paragraph break, so `<title>Web</title><p>Site</p>` holds two words in two paragraphs. Comments and processing instructions inside a node are not part of its text. An atomic item is searched as its string value.

**Match options.**

- `case insensitive` (the default) folds case; `lowercase` and `uppercase` match text written in that case.
- `diacritics insensitive` (the default) ignores combining marks.
- `stemming` uses the Snowball stemmer of the `language` option, English when there is none (decision [`english-stemming`](../decisions/english-stemming.md)). A language without a Snowball stemmer, such as Czech or Latin, matches words as written, and so does a word of more than 1,000 bytes. The `language` option must be an `xs:language` (`XPTY0004`) with a two- or three-letter primary subtag (`FTST0009` otherwise).
- `wildcards`: `.` is any character, with `.?`, `.*`, `.+` and `.{n,m}`; `\` escapes a character. Escaped punctuation at the end of a word is not part of it, as the text's words leave it out (`specialist\.` finds `specialist.`). A wrong pattern raises `FTDY0020`.
- `thesaurus at "uri"` reads the document at that URI from the available documents (decision [`xqft-resources`](../decisions/xqft-resources.md)), in the format of the W3C suite's `thesaurus.xsd`: `entry` elements, each a `term` with `synonym`s, each a `term` with `relationship`s (`UF`, `NT`, `broader term`, … in short or long form). A term is searched with the terms it leads to, `relationship` and `levels` limiting which; a missing thesaurus raises `FTST0018`. Urdr has no default thesaurus, so `thesaurus default` uses none.
- `stop words at "uri"` reads the text resource at that URI, words separated by white space; a missing list raises `FTST0008`. A stop word in the query matches any one word of the text. Urdr has no default stop words.
- Extension options Urdr does not know are ignored.

**Positional filters** follow the formal semantics: `window` and `distance` join the parts of a match into one span. As the Full Text 3.0 test suite expects, `ordered` applies before the other filters of the same selection, and `different sentence` (or `paragraph`) needs at least two parts, no two of them inside one and the same sentence. `entire content` needs every word of the text covered by parts that are each contiguous.

**Scores** are between 0 and 1. A `contains text` that is false scores 0; one that is true scores `1 - 0.5 / n` for the `n` ways its selection matches the best item, so more occurrences score higher. `and` takes the lower score of its operands, `or` the higher, `fn:not` one minus the score. A path or filter scores the best of its items; in `for $x score $s in E`, an item a predicate chose has that predicate's score, any other item 1. Any other expression scores 1 if its effective boolean value is true and 0 otherwise. Weights must be between -1000 and 1000 (`FTDY0016`) and do not change scores yet.

**Limits.** Combining matches can multiply them (`ftand` takes every pair, `occurs` and `ftnot` every combination), so an evaluation step that would hold more than 100,000 matches stops with `urdr:LIMT0001`. `occurs … times` is computed without the exponential construction of the formal semantics but gives the same answers. The matches, and the words of the text and of the query, count toward the query's memory limit (`urdr:LIMT0001`): a text needs about 10 to 20 times its size while it is searched. The time limit and cancelling hold while a text is matched too.

The server reports Full Text in the protocol handshake as `XQFT30` in `Welcome.languages` (invariant 12, spec/protocol §4), as Update is reported as `XQUF30`.

Unsupported-feature errors never count as passes in the test suite (decision [`xqft-scoring`](../decisions/xqft-scoring.md)). The suite gate (`engine_passes_enough_of_the_suite` in `urdr-qt3-runner/tests/xqftts.rs`) requires 85% of applicable tests.
