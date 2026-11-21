- `urdr-xml-serialize`: Serialization 3.1 in full: the `xhtml`, `html`,
  `text` and `adaptive` methods next to `xml` and `json`, every
  serialization parameter (indentation, encodings, CDATA sections,
  doctypes, character maps, Unicode normalization, ...), parameter
  documents, and encoded output with `serialize_to_bytes` (P1-04).
- `urdr-xq-functions`: `fn:serialize` with an options map or an
  `output:serialization-parameters` element (P1-04).
- `urdr-engine`: result items follow the query's `declare option
  output:...` declarations; an output method or parameter the request
  sets explicitly wins, and `QueryRequest::output_method` is now an
  `Option` (decision `output-precedence`).
- `urdr-qt3-runner`: serialization assertions use the parameters the test
  query declares, including parameter documents.
- `clients/typescript`: a query without an `output` option leaves the
  method unspecified, so the query's own declaration applies.
