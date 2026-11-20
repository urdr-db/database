# One reading of a TEI choice

Taken on 20 Nov 2026, for work package FT-02.

TEI `choice` holds alternative readings of the same text side by side,
such as `<abbr>dns</abbr>` and `<expan>dominus</expan>`. The full-text
index reads one of them: the first child on the index's `prefer` list,
which is `expan`, `reg`, `corr` by default (the editor's reading), or the
first child when none is listed. So `dominus` is found and `dns` is not.
An index can list other readings, such as `abbr`, `orig` and `sic` for
diplomatic searching.

Chosen over indexing both readings as alternatives at the same place,
which needs several spellings of a word when the choice sits inside it,
and over reading both one after the other, which makes the made-up word
"dnsdominus".
