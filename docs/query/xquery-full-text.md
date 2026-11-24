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

Not built yet: lowering a query with `contains text` or a score variable raises `urdr:NIMP0001`, and the protocol handshake does not report the Full Text feature until evaluation is complete.
