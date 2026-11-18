# Serialization (`urdr-xml-serialize`)

Serialization turns query results (nodes, numbers, strings, maps, arrays)
into text a client can read, following W3C Serialization 3.1.

## Methods

- **`xml`**: nodes as XML markup. Atomic values are written as text, with
  a space between neighbours. An element written on its own carries the
  namespace declarations it needs, so the output is a valid XML fragment.
  A lone attribute is an error (`SENR0001`), because XML has no way to
  write one outside an element.
- **`json`**: maps become objects, arrays become arrays, numbers and
  booleans stay themselves, other atomic values become strings, the empty
  sequence becomes `null`, and an element or document becomes a string of
  its XML. More than one item is an error (`SERE0023`), as are NaN and
  infinity (`SERE0020`) and function items (`SERE0021`).
- `xhtml`, `html`, `text` and `adaptive` are not implemented yet
  (`SEPM0016`). Indentation and character maps are not implemented yet.

The protocol serializes each result item on its own (`spec/protocol`,
section 4), so a query returning two attributes sends two JSON values,
which the client shows as an array.

## Where Urdr differs from the specification

With the `json` method, an attribute is written as its value:
`@num="1"` becomes `"1"`. Serialization 3.1 makes this an error, since the
JSON method writes nodes with the XML method and that cannot write a lone
attribute. Returning attribute values is the everyday case for a
dictionary lookup, so the maintainer chose to allow it (Phase 1 slice 1).
This is the only departure.

## Canonical XML

`canonical(node)` writes Canonical XML 1.1 with comments: no XML
declaration or DOCTYPE, `<a></a>` for empty elements, attributes sorted,
namespace declarations only where they change, and fixed escaping. Two
documents are "canonical-equal" when this gives the same string; the
round-trip tests compare documents this way.

## Writing stored documents back (`write_events`)

A stored document must come back as its author wrote it (invariant 21).
The node store keeps the parser's events, and `write_events` turns them
back into text. It writes `&eacute;` as `&eacute;` (not `é`), keeps CDATA
sections and the DOCTYPE with its internal subset, leaves out attributes
the DTD filled in, keeps `<a/>` as `<a/>` and writes `>` in text as is.

The only differences from the original file are whitespace the parser
never reports: inside tags (`<a  b="1" >`) and between the nodes outside
the document element, where a line feed is written. The output parses to
the same events and is canonical-equal to the original.
