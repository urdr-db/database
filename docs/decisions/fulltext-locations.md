# Full-text hit locations

Taken on 24 Nov 2026, for work package FT-05.

A full-text hit says where it is in the source, as a printed edition is
cited "folio 47r, line 12". `ft:snippet` puts `page`, `column` and `line`
attributes on its `snippet` element for the first matching word it shows,
and a new function `ft:locate($node, $query)` returns one `location`
element for every matching word of the node, with the same attributes,
its word number, and the word as written.

A word is on the page of the last TEI `pb` before it, the column of the
last `cb` after that, and the line of the last `lb` after that (or
`milestone` with `unit` `page`, `folio`, `leaf`, `column` or `line`).
Pages and columns are named by `n`; a line by its `n`, or else by counting
the `lb` since the last page or column break. An attribute is left out
when the text marks no such break.

The maintainer chose both over only snippet attributes (a unit with
several hits would say where only the first is) and over only
`ft:locate` (a result list would have to join the two itself).
