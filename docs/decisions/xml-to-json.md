# XML to JSON

Taken on 20 Nov 2026, for work package P1-07.

A direct mapping of XML to JSON, besides the W3C functions:

- elements become objects;
- attributes become `@name` members;
- elements with only text become strings;
- repeated elements become arrays, and a per-request list of names makes those names arrays always;
- mixed content becomes `#text` (the whole text) and `#content` (the parts), never XML strings.
