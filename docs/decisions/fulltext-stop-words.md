# Stop words in the full-text index

Taken on 20 Nov 2026, for work package FT-01.

The full-text index keeps every word, including the most common ones
(Czech `a`, `v`, `se`; Latin `et`, `in`; English `the`, `of`). The
analyzer only marks them as stop words, and searches ignore them when
ranking plain word searches.

Chosen over leaving them out of the index, which would make the index
about a quarter smaller but let phrases such as "v nebi" or "to be or not
to be" match too loosely. Editions and dictionary examples are often
searched by exact phrase.
