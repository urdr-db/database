# Accent- and case-insensitive matching

Taken on 20 Nov 2026, for work package P1-34 (b).

Queries ask for accent- and case-insensitive matching with an Urdr
collation whose equality is the value index's fold (`urdr_collation::fold`,
decision 43): `starts-with(lemma, "vse", $fold)`, or
`declare default collation` with `=`. Because its notion of equal is
exactly the fold, the value index's folded keys answer such lookups
exactly, for equality and prefixes alike.

Chosen over an `urdr:fold()` function (non-standard, and the planner would
have to find it inside comparisons) and over UCA primary strength (pure
W3C, but its notion of equal differs slightly from the fold, so the index
could not answer it safely).
