# Word breaks at elements in full-text units

Taken on 20 Nov 2026, for work package FT-02.

When the full-text index reads a unit's text, words break at the start and
end of every element. An index lists *inline* elements whose text joins
the text around them instead, so `Ma<hi>r</hi>tin` is the one word
"Martin". Skipped elements are left out, and a change of `xml:lang` also
breaks words.

Chosen over joining at every element, which glues neighbours such as
`<orth>pes</orth><pos>n</pos>` in a dictionary entry into one made-up
word, and over guessing from whitespace alone, which fails the same way.
The default list is decision `fulltext-default-inline`.
