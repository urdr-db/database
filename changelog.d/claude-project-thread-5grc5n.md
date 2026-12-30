- `urdr-fulltext`: read postings faster. Unit numbers that stay (U-11) had made the slowest phrase
  and proximity searches about 10% slower at 100 MB; numbers of one byte, nearly all of them, are
  now read without a call, which makes these searches 10 to 15% faster than before U-11.
