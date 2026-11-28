- `urdr-xq-functions`: `normalize-space`, `lower-case`, `upper-case`, `substring` and `string-join` give
  their argument back when there is nothing to change, and build their result in one pass otherwise. A
  grouping key of four such calls takes 0.97 µs instead of 1.16 µs; the `group` and `sort` workloads of
  the XSLT comparison take 0.50 s and 0.83 s instead of 0.53 s and 0.85 s (X-02).
