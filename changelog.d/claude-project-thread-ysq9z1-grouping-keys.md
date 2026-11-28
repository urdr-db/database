- `urdr-xslt`: `xsl:for-each-group` with a key that is plainly one atomic value for every item (a call of
  `string`, `lower-case`, `count` and the like, `||`, a comparison with `=`) no longer makes an array
  for each item: the grouping workload of the Saxon comparison takes 0.56 s instead of 0.74 s (X-02).
- `urdr-xq-functions`: `urdr:group-by` and `urdr:group-adjacent` take one atomic value in place of an
  array for an item with that key alone, and a function that takes a double no longer writes out the
  digits of an integer argument to convert it (`substring($s, 1, 1)`) (X-02).
