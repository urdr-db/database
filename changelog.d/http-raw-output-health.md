- `urdr-http-api`: `POST /v1/query?output=raw` answers with the whole result
  serialized as the query declares (`output:method` html, text and so on)
  and its media type; `GET /v1/health` says the server is up, without a
  login (decision `http-scope`).
- `urdr-engine`: `Session::execute_document` and
  `Transaction::execute_document` serialize a query's whole result as one
  document, with its method and media type.
