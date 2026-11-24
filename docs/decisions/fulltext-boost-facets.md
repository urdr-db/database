# Full-text boosts as an option, facets as a recipe

Taken on 24 Nov 2026 by Martin, for work package FT-04.

`ft:search` gets a `boost` option that weights hits by the element name of
their unit, for example `map { 'boost': map { 'lemma': 3 } }` to rank a
match in a headword above one in an example. Ranking is something a query
cannot change after the fact, so it belongs in the function.

Facets (hit counts per element or attribute value) get no function of
their own. The documentation shows them as an XQuery `group by` over the
hits of `ft:search`. A dedicated `ft:facets` would add API to keep stable
and would be no faster than `group by` without a value index behind it.

Other options considered: building both, and leaving both out of 1.0.
