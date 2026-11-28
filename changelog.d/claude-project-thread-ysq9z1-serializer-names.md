- `urdr-xml-serialize`: writing a result takes a third of the time for XML and half for HTML (the 20 MB
  dictionary 77 ms instead of 260 ms). An element no longer compares its empty prefix and namespace
  with its parent's byte by byte (on processors with AVX-512, glibc's `memcmp` takes about 100 ns for
  two empty strings), lists its children or copies its name in lower case, and text is searched for
  characters to escape through a table. The output is the same (X-02).
