- `urdr-nodestore`: reading part of a document (decision `partial-reads`)
  no longer builds a label for each record it leaves out, and label
  lengths are worked out from each code's first byte instead of decoding
  its value. On the 100 MB dictionary benchmark, fetching one entry from
  a named document and the prefix lookup are about 10 to 15% faster at
  the 99th percentile.
