# English stemming with rust-stemmers

Taken on 24 Nov 2026 by Martin, for work package FT-06.

`using stemming` on English text uses the Snowball English stemmer from
the `rust-stemmers` crate (MIT, on the `deny.toml` allowlist), so English
works without a word list. A lemmatizer word list (decisions 21 and
`lemma-lists`) wins where one is configured for the language. XQuery Full
Text queries cannot name a word list yet, so for now they always use the
Snowball stemmer; the precedence applies once lemma lists can be
configured (FT-07). The Full
Text test runner does not load the suite's own English stemming
dictionary, so its score measures real stemming.

The crate is widely used (Tantivy depends on it) but its last release was
in 2019; Martin accepted that, since the Snowball English rules have not
changed in years and the crate has no `unsafe` code.

Other option considered: swappable word lists only, as for Czech and
Latin, which needs no new dependency but leaves English without a list
matching only exact words.
