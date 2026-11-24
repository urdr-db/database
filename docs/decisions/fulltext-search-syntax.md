# Near, fuzzy and wildcard searches in the search-box syntax

Taken on 24 Nov 2026 by Martin, for work package FT-04.

The query string of `ft:search` (decision `fulltext-functions`) gains:

| Written | Finds |
| --- | --- |
| `"nebe země"~5` | both words, in this order, at most 5 words apart |
| `nebe NEAR/5 země` | both words within 5 words, in either order |
| `n?bi` | `?` is exactly one letter |
| `ne*e` | `*` is any number of letters, also inside a word |
| `vesmyr~` | words one or two edits away (two only for longer words) |
| `vesmyr~1` | words at most one edit away |

An edit is one letter added, removed or changed, counted after folding
(decision 43). Wildcards and fuzzy words expand to the matching words of
the index's term dictionary, capped like prefixes at 10,000 words with a
clear error above that; a wildcard at the start of a word reads the whole
dictionary and is slow on large collections. They work with and without
an index.

Martin wants both the W3C standard and this syntax: W3C XQuery Full Text
(`contains text`, FT-06) is built as well, on the same machinery
underneath, so the two behave alike where they overlap. The search-box
syntax offers more, such as fuzzy words, which W3C Full Text lacks.

Other options considered: an options map only (`map { 'distance': 5 }`),
which a visitor in a search box cannot use and which applies to the whole
query; and W3C Full Text alone, which has no fuzzy search. The cost of
the chosen syntax is that `~` and `?` become special, so a literal `?`
needs quoting.
