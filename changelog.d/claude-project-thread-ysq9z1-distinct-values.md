- `urdr-xq-functions`: `fn:distinct-values` compared each value with every distinct value kept so
  far, so 40,000 distinct strings took 9 s. With the codepoint collation it now looks values up in a
  table by map key, as `urdr:group-by` does, and takes time in proportion to their number. The
  result is the same, for `NaN`, numbers of different types and dates with and without a timezone
  too (X-02).
