- `urdr-xml-parse`: UTF-8 documents in memory are cut into markup and text
  by our own tokenizer in safe Rust (SIMD search through `memchr`, UTF-8
  checked once per document), giving exactly what `quick-xml` gave; reading
  XMark with a handler goes from about 290 to 385 MB/s (decision
  `own-xml-tokenizer`). The XML conformance test runs every case both as a
  stream and from memory.
