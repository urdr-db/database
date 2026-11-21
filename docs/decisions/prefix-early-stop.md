# Prefix lookups stop early; values that break the bound are filed apart

Taken on 21 Nov 2026 by the maintainer, after prefix lookups in the 1 GB
dictionary missed their target (20 ms at p99) at 68 ms.

A top-N prefix lookup, such as the first 50 lemmas starting with `str` in
Czech order, read every matching value index entry to be sure of its
first 50: 117,000 for `str`. The index files values by their folded keys
(accents removed, case folded), in byte order. For space, `-`, `.`, the
digits and `a`–`z`, that order is the root UCA order and the Czech,
Slovak and English order, and every character that folds to them sorts
where they do or after them (`č` after `c`, Czech `ch` after `h`). So a
lookup can stop once the last key it read already sorts after the last of
the first N it keeps (`urdr_collation::FoldedBound`,
`ValueIndex::starts_with_until`), reading only the keys that leave that
one for another character.

A test over every Unicode character found the ones that break that
rule: the combining Latin letters (U+0363 to U+036F and a few more, as in
`uͦ`), which folding drops but the collations sort as letters, and
isolated Arabic vowel marks, which fold to a space but sort before it. In
Czech and Slovak, a `čh` folds to `ch` but is not the letter `ch`. Values
with any of these are filed apart in the value index, under their own key
byte (entry layout 4), and every lookup reads all of them. An index of an
earlier layout is rebuilt when its database opens; the 1 GB dictionary
took 60 s on a 4-core machine. The index does not grow.

Prefix lookups at 1 GB: p99 68 → 9 ms, median 12 → 6 ms.

Chosen over two other options. Counting such values per path and
stopping early only where there are none also changed the format, and a
single `uͦ` among the lemmas, common in editions of medieval texts, would
have made every lemma lookup slow again. Keeping the format without the
early stop left prefix lookups at about 68 ms.
