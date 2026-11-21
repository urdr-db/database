# XML to JSON

Taken on 20 Nov 2026, for work package P1-07.

A direct mapping of XML to JSON, besides the W3C functions:

- elements become objects;
- attributes become `@name` members;
- elements with only text become strings;
- repeated elements become arrays, and a per-request list of names makes those names arrays always;
- mixed content becomes `#text` (the whole text) and `#content` (the parts), never XML strings.

## Details settled while building it

Recorded on 21 Nov 2026, when the mapping was built for server results:

- An element with attributes and only text keeps the text as `#text`: `{"form": {"@n": "1", "#text": "dům"}}`.
- A document is mapped as its content, so a stored document gives `{"TEI": {...}}`. A text, comment or processing-instruction node on its own is its text.
- The mapping is the default for JSON results from the server. `fn:serialize` keeps the W3C form, and a request gets it back with `json-nodes` set to `w3c` (`?json=w3c` over HTTP) or by setting `json-node-output-method`.
- The parameters are Urdr's own, in the namespace `urn:urdr:serialization`: `json-nodes` (`direct` or `w3c`) and `json-arrays`.
