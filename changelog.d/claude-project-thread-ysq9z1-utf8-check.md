- `urdr-xml-parse`: reading a document held in memory checks that it is UTF-8 with `simdutf8`, several
  bytes at a step, which takes about a tenth off reading a large document (the 20 MB dictionary 115 ms
  instead of 127 ms). Input that is not UTF-8 gets the same error at the same place (X-02).
