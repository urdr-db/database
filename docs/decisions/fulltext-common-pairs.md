# Pairs of common words in the full-text index

Taken on 24 Nov 2026 by Martin.

Besides every word, the full-text index keeps each two common words that
stand one right after the other in a unit as one more term, a *pair
term*, at the position of the first: Czech `a a`, `k tomu`, `v tom`,
English `of the`. A common word is a stop word of any of the languages
(decision `fulltext-stop-words`), whatever the language of the text, so
the index and a search decide the same pairs from the words alone. A
phrase is looked up by the pair term of each two common words next to
each other and by its other words alone, each at its offset in the
phrase, so "a a" reads one short list instead of the two longest lists
in the index. Answers, scores and the order of hits stay the same.

Pair terms start with a character no word has (U+0002, beside the
U+0001 of lemma keys), so they sort before every word, and prefix,
wildcard and fuzzy searches never see them. They are not words: units keep their number of words, and ranking
is unchanged. Changing which words are common changes the pairs, so the
index layout version went up and indexes are rebuilt once.

Chosen over decoding the common words' postings faster, which would make
such phrases a few times quicker but still read the longest lists in the
index, and over leaving these phrases slow. At the 1 GB dictionary
benchmark, the first 20 hits of "a a" take 23 ms instead of 70, and of
"v a" 13 ms instead of 60; the gate's phrase p99 went from 50 to 27 ms,
and phrases of rarer words are unchanged. The cost is about 60 MB more on
disk (2.66 to 2.72 times the XML); the import time did not change
measurably (170 and 167 s), and rebuilding the full-text index of an
existing 1 GB database once took under a minute.
