# Serialization (`urdr-xml-serialize`)

Serialization turns query results (nodes, numbers, strings, maps, arrays)
into text a client can read, following W3C Serialization 3.1 (work package
P1-04). Think of it as printing: the result lives in memory as a tree of
values, and serialization puts it on paper. The *output method* picks the
paper format, and the *serialization parameters* are the print settings.

## Methods

- **`xml`** (the default): nodes as XML markup. Atomic values are written
  as text, with a space between neighbours. An element written on its own
  carries the namespace declarations it needs, so the output is a valid
  XML fragment. A lone attribute is an error (`SENR0001`), because XML has
  no way to write one outside an element.
- **`xhtml`**: XML that browsers also read as HTML. Empty void elements
  are written `<br />`, other empty elements `<p></p>`, and a `<head>`
  gets a `<meta http-equiv="Content-Type">` element.
- **`html`**: HTML. Void elements have no end tag (`<br>`), `script` and
  `style` content is not escaped, boolean attributes are minimized
  (`<option selected>`), processing instructions end with `>`, and
  non-ASCII characters in URI attributes such as `href` are `%`-escaped.
  HTML elements are recognized in any letter case.
- **`text`**: only the text, with no markup and no escaping.
- **`json`**: maps become objects, arrays become arrays, numbers and
  booleans stay themselves, other atomic values become strings, the empty
  sequence becomes `null`, and an element or document becomes a string of
  its markup (written with `json-node-output-method`, `xml` by default).
  Server results write elements and documents as plain JSON objects
  instead ([below](#xml-as-plain-json)).
  More than one item is an error (`SERE0023`), as are NaN and infinity
  (`SERE0020`), function items (`SERE0021`) and duplicate keys
  (`SERE0022`, unless `allow-duplicate-names`).
- **`adaptive`**: every item in a readable form, for debugging: strings in
  quotes (`"a"`), `true()`, `1.5e0` for doubles, `xs:date("2026-11-21")`
  for other types, `map{"k":1}`, `[1,2]`, `name="value"` for attributes and
  `fn:count#1` for functions. Items are separated by a line feed. A
  document, element, text, comment or processing instruction is written
  by the XML method with the parameters as they are, so with an XML
  declaration unless `omit-xml-declaration` is set. Queries and
  `fn:serialize` set it by default; `xsl:output` does not. A character
  the encoding lacks never stops this method (see Encodings below).

The HTML and XHTML methods write HTML5 (`<!DOCTYPE html>`) unless
`html-version` (or, for `html`, `version`) says `4.0`. The HTML version
asked for must be between 1.0 and 5.0, the versions Serialization 3.1
defines the methods for; another one is `SESU0013`, as is an XML version
other than 1.0 and 1.1. The HTML5 DOCTYPE
is written only before an `html` element the method treats as HTML (in no
namespace or the XHTML namespace), not before an `html` in another
namespace. With HTML5, elements in the XHTML, SVG and MathML namespaces
are written without a prefix; a prefix for one of those namespaces is
still declared on an element whose attributes use it.

## Parameters

All parameters of Serialization 3.1 are supported: `allow-duplicate-names`,
`byte-order-mark`, `cdata-section-elements`, `doctype-public`,
`doctype-system`, `encoding`, `escape-uri-attributes`, `html-version`,
`include-content-type`, `indent`, `item-separator`,
`json-node-output-method`, `media-type`, `method`, `normalization-form`,
`omit-xml-declaration`, `standalone`, `suppress-indentation`,
`undeclare-prefixes`, `use-character-maps` and `version`.

A few behaviours the specification leaves to the implementation:

- **Indentation** is two spaces per level. Whitespace is never added
  inside an element that holds text, inside `xml:space="preserve"`, or
  inside an element named in `suppress-indentation`. With `html` and
  `xhtml` it is also not added around phrasing elements such as `b` or
  `span`, or inside `pre`, `script`, `style`, `textarea` and `title`,
  because a browser would show it.
- **Encodings**: UTF-8, UTF-16 and every encoding the WHATWG Encoding
  Standard can write (US-ASCII, ISO-8859-1, windows-1250, ...). A character
  the encoding lacks becomes a character reference (`&#xE9;`) in text and
  attributes, a `\uXXXX` escape in JSON, and an error (`SERE0008`) where
  neither is possible, such as in a comment or with the `text` method.
  The `adaptive` method raises no such error: there the character
  reference is written in those places too (`<!--&#xAA;-->`, `"&#xAA;"`
  for a string). The method is for a person to read, it is meant to write
  any value without a serialization error, and Serialization 3.1
  (section 10) leaves it to the implementation what happens when one
  would arise.
  Other encodings are `SESU0007`.
- **Text with escaping disabled** (XSLT's `disable-output-escaping`,
  decision `disable-output-escaping`): a text node marked by
  `urdr:unescaped-text` is written as it is with every method, also in a
  `cdata-section-elements` element. A character the encoding lacks is
  then `SERE0008`.
- **Control characters**: with `version="1.1"` the C0 controls other than
  tab, line feed and carriage return are written as character references
  in text and attributes. XML 1.0 has no way to write them, so with the
  default `version="1.0"` they are `SERE0006`.
- **Quotes in attribute values** are written `&#34;`, which XML and every
  HTML version read the same way.
- **`normalization-form`**: `NFC`, `NFD`, `NFKC` and `NFKD`, applied to
  text, attribute values and CDATA sections; `fully-normalized` is written
  as NFC, and a text node or attribute value that begins with a combining
  character is `SERE0012`.
- **Processing instructions** written with the `html` method end with
  `>`, so one that contains `>` is `SERE0015`.
- **`doctype-public`** may hold only the characters of an XML public
  identifier; any other is `SEPM0016`.
- **`escape-uri-attributes`** writes the non-ASCII characters of a URI
  attribute as `%HH` escapes of their UTF-8 bytes, after normalizing the
  value to NFC (as RFC 3987, section 3.1, does when turning an IRI into a
  URI) unless `normalization-form` asks for another form.
- **Character maps** replace characters in text, attribute values and JSON
  strings with their string, written without escaping, and are not
  normalized. They do not apply to a URI attribute that
  `escape-uri-attributes` escapes (Serialization 3.1, section 11).
- **`doctype-system` and `standalone`** need a well-formed document with
  the `xml` and `xhtml` methods: a result with more or fewer than one
  element at the top, or with text there, is `SEPM0004`. Urdr raises the
  error instead of leaving the declaration out.
- **Element names in a parameter document** (`cdata-section-elements`,
  `suppress-indentation`) without a prefix are in the default namespace
  declared on the parameter's element, as names in the prolog are in the
  default element namespace.

## Where the parameters come from

- **`fn:serialize($items, $options)`** takes a map (`map { "method":
  "json", "indent": true() }`) or an `output:serialization-parameters`
  element. It defaults to no XML declaration.
- **A query's prolog**: `declare option output:method "json";` and the
  other parameters, in the namespace
  `http://www.w3.org/2010/xslt-xquery-serialization`.
- **The request**: the wire protocol's output method and parameters, and
  the HTTP API's `Accept` header.

For server results the query's declarations apply by default, and
whatever the request sets explicitly wins over them (decision
`output-precedence`). A request that leaves the output method unspecified
gets the query's method, or `xml`. `output:parameter-document` and a
request's `use-character-maps` are not available on the server, because
reading a file needs file access that queries do not have (invariant 15).

The protocol serializes each result item on its own (`spec/protocol`,
section 4), so a query returning two attributes sends two JSON values,
which the client shows as an array. Items have no XML declaration unless
the query or request asks for one.

## Where Urdr differs from the specification

For server results with the `json` method, an attribute is written as its
value: `@num="1"` becomes `"1"`. Serialization 3.1 makes this an error,
since the JSON method writes nodes with the XML method and that cannot
write a lone attribute. Returning attribute values is the everyday case
for a dictionary lookup, so the maintainer chose to allow it (Phase 1
slice 1). `fn:serialize` follows the specification and raises `SENR0001`
(maintainer's choice, 21 Nov 2026). In the library this is the
`json_attribute_values` parameter, off by default.

## XML as plain JSON

Server results with the `json` method write elements and documents as
plain JSON objects (decision `xml-to-json`), not as a string holding their
XML. XML and JSON are shaped differently: XML has names, attributes and
text mixed in between child elements, JSON only objects, arrays and
strings. So the mapping is a convention, chosen to read naturally for
dictionary entries and to lose no text in TEI-style mixed content:

| XML | JSON |
| --- | --- |
| `<form>dům</form>` | `{"form": "dům"}` |
| `<form/>` | `{"form": ""}` |
| `<form n="1"/>` | `{"form": {"@n": "1"}}` |
| `<form n="1">dům</form>` | `{"form": {"@n": "1", "#text": "dům"}}` |
| `<e><a>1</a><b>2</b><a>3</a></e>` | `{"e": {"a": ["1", "3"], "b": "2"}}` |
| `<p>Vidím <hi>nebe</hi>.</p>` | `{"p": {"#text": "Vidím nebe.", "#content": ["Vidím ", {"hi": "nebe"}, "."]}}` |

- An element is a member named by its prefixed name (`tei:hi`); its
  attributes are `"@name"` members (`"@xml:lang"`).
- Child elements are members by name, in the order each name first
  occurs. Siblings with the same name become one array.
- Mixed content, child elements with text that is not only whitespace,
  keeps both forms: `"#text"` is the element's whole text (its string
  value) and `"#content"` the parts in order.
- Values stay strings. Whitespace-only text between elements, comments,
  processing instructions and namespace declarations are left out.
- A document is mapped as its content: `{"TEI": {...}}`. A text, comment
  or processing-instruction node is its text, an attribute its value.

Two parameters of Urdr's own, in the namespace `urn:urdr:serialization`,
change this. A request names them `Q{urn:urdr:serialization}json-arrays`
and `Q{urn:urdr:serialization}json-nodes`; the HTTP API takes them as
`?arrays=` and `?json=` (`docs/http-api.md`).

- `json-arrays`: element names, separated by spaces or commas, that are
  always arrays, even when one occurs alone. With `sense`, a dictionary
  entry's senses are always `entry.sense[0]`, `entry.sense[1]`, ...
- `json-nodes`: `direct` (the default for server results) or `w3c`, the
  string of markup that Serialization 3.1 describes.

Setting `json-node-output-method`, in the query or the request, also asks
for the W3C form, unless `json-nodes` is set as well. `fn:serialize`
always follows the specification. In the library these are
`Params::json_nodes` and `Params::json_arrays`, `W3c` and empty by
default.

## Canonical XML

`canonical(node)` writes Canonical XML 1.1 with comments: no XML
declaration or DOCTYPE, `<a></a>` for empty elements, attributes sorted,
namespace declarations only where they change, and fixed escaping. Two
documents are "canonical-equal" when this gives the same string; the
round-trip tests compare documents this way. `tests/c14n.rs` checks it
against the examples of section 3 of the Canonical XML 1.1
Recommendation, except 3.5 (it needs an external entity, which the parser
does not load) and 3.7 and 3.8 (document subsets, which `canonical` does
not take).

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

`write_events` takes a list of events. `EventWriter` writes the same text
one event at a time from borrowed strings: `start_element`, then
`namespace` and `attribute` for what the start tag holds, then
`start_end`, and so on. The node store writes a stored document with it
straight from its records (`StoredDocument::to_xml`), so that fetching a
document does not first copy every name and string into a list of events
(performance review of 25 Nov 2026, finding R6). `write_events` is a loop
over `EventWriter::event`, so the two cannot differ.

## Speed

Writing markup is one pass over the tree, and two things keep the work
for each node small:

- Text and attribute values are written in runs. Most characters are
  written as they are (letters, digits, most punctuation, and in content
  also tabs and line feeds; with a Unicode encoding nearly every
  character past ASCII too), so the writer looks for the next character
  that needs an escape or a check and copies everything before it at
  once. Where the tree lends a value (`TreeSource::string_value_ref`) it
  is written from the tree, without a copy of its own.
- An element asks for its in-scope namespaces only when it may need a
  declaration. An element with no declarations of its own
  (`TreeSource::declares_namespaces`), written with the same prefix and
  namespace as its parent, needs none: it has what its parent has. In a
  document with one namespace, or none, that is every element but the
  first.

What indentation and the HTML rules need to know about an element (is it
inline, does it hold text, its name in lower case) is worked out only
when `indent` is on or the element is an HTML one.

On the identity transformation of the [XSLT comparison](../testing/xslt-comparison.md)
(20 MB, 1.2 million nodes) writing the result takes 1.3 thousand million
instructions; it took 3.5 before these shortcuts.

## Conformance

On the QT3 suite (21 Nov 2026), the six `method-*` test sets pass 331 of
336 applicable tests; the other five need `fn:unparsed-text`.
`fn-serialize` passes 102 of 161: 51 of the rest need schema import, and
the others `fn:parse-xml` or a `fn:doc` source.
