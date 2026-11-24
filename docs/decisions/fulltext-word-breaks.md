# Words across line and page breaks

Taken on 24 Nov 2026, for work package FT-05.

A TEI milestone with `break="no"` (`lb`, `pb`, `cb`, `gb` or `milestone`,
in the TEI namespace or none) sits inside a word, as TEI's `att.breaking`
says: full-text units read `bene<lb break="no"/>dicite` as one word,
`benedicite`. Whitespace around the milestone is dropped, and so is one
transcribed hyphen before it (`-`, `‐`, `¬`, `⸗` or `=`), as editions
keep the scribe's line-end hyphen. Every other milestone breaks words, as
other elements do (decision `fulltext-inline-elements`), and `break`
values other than `no` (`yes`, `maybe`) break too.

Indexes built before this rebuild, as `ANALYZER_VERSION` is now 2.
