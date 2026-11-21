- `urdr-xq-exec`: `fn:json-doc` reads the resource's bytes through the new
  `AvailableDocuments::resource_bytes` and detects UTF-16 and UTF-32 as RFC
  7159 says; bytes that are not valid in that encoding raise `FOUT1200`.
  `fn:unparsed-text` and its siblings raise `FOUT1190` for an unknown
  encoding and `XPTY0004` for an encoding argument that is not one string.
  `fn:error` raises `XPTY0004` (`XPTY0117` for `xs:untypedAtomic`) for a
  code that is not an `xs:QName` (P1-05).
- `urdr-xq-functions`: `fn:resolve-uri` raises `FORG0002` for an invalid
  URI and for a relative base URI; `fn:string` raises `FOTY0013` for a
  function item (P1-05).
