- `urdr-xslt`, `urdr-xml-serialize`: the principal result tree is built with the output
  definition's `item-separator`, whose whitespace is now kept; `escape-uri-attributes`
  escapes URI attribute values in NFC (X-04).
- `urdr-qt3-runner`: the XSLT runner compares `assert-serialization` files with CRLF line
  ends read as LF (X-04).
