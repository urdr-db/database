# XML parser (`urdr-xml-parse`)

Every document Urdr stores goes through this parser first. It reads bytes,
checks that they are well-formed XML 1.0, and hands on a stream of events
(start tag, text, end tag, comment, ...) that the storage layer turns into
nodes.

## What it does

- **Tokenizing** is done by our own tokenizer (`src/tokenize.rs`,
  decision `own-xml-tokenizer`), which cuts a document exactly as
  `quick-xml` does (decision D11). It is fast but lenient, so the parser
  re-checks everything it lets through:
  names, characters, attribute syntax, comments, processing instructions,
  the XML declaration, where text may appear, and so on.
- **Encodings**: UTF-8, UTF-16 (with byte order mark), ISO-8859-1,
  US-ASCII and the other encodings of the WHATWG standard, such as
  Shift_JIS or windows-1250. The declared encoding must agree with the
  bytes.
- **Namespaces**: every element and attribute name is resolved to a
  namespace URI, and the rules of Namespaces in XML 1.0 are enforced. It
  can be turned off (`ParseOptions::namespaces`).
- **DTD**: the internal subset is read for entity declarations and for
  attribute types and defaults. Element declarations are only checked for
  syntax: the parser does not validate (validation comes in Phase 2,
  decision 20 in `docs/decisions.md`). Each attribute event says which
  identifier type the DTD declares for it (`Attribute::declared`: `ID`,
  `IDREF`, `IDREFS`, another type, or `CDATA`); `xml:id` is always `ID`,
  and its value is whitespace-collapsed (xml:id 1.0, section 4).
  In-memory trees keep the type, so `fn:id` and `fn:idref` can find
  elements by their IDs (`NodeHandle::is_id`, `is_idrefs`). Stored
  documents do not keep attribute types yet, so in the database only
  `xml:id` counts as an ID.
- **Entities**: references are expanded, and the parser reports where each
  expansion starts and ends.

## Documents held in memory

`Parser::new` reads any stream. A caller that already has the whole
document as bytes uses `Parser::from_bytes`, as `parse_tree`,
`parse_document`, `parse_to_events`, `fn:parse-xml` and the XSLT
engine's readers of source documents and stylesheet modules do. For UTF-8, which most documents are, our own tokenizer then reads the
bytes where they lie: no buffered reader in between, and no copy of each
tag and text into a buffer before it is checked. It checks UTF-8 once
for the whole document, finds markup with `memchr` (SIMD, from safe
code), and gives exactly the pieces, positions and errors `quick-xml`'s
reader gives for the same bytes, which its unit tests hold it to over
the files of the XML conformance suite and random documents. Other encodings, and
XML 1.1 documents (whose line ends are translated before tokenizing), go
the way of `Parser::new`. Both give the same events, positions and
errors; `tests/memory.rs` holds them to that.

A stream is cut by the same tokenizer, in a sliding window: each read
(64 KiB) is checked for UTF-8 and added to the window, the tokenizer cuts
what is there, and the used part is dropped before the next read. A piece
that reaches the window's end may go on in the next read, so it is looked
at again with more text; a piece longer than 64 KiB only each time it has
doubled, which keeps the work in proportion to its length. The window
holds one read, or the longest single tag, text or comment. Entity
replacement text is read in a window too.

Reading the 20 MB dictionary of the Saxon comparison
(`docs/testing/xslt-comparison.md`) into events takes 2.2 thousand
million instructions from memory, against 3.4 before; a third of the
difference is the in-memory road, the rest is less work per event on
both roads: text of an XML 1.0 document is checked for forbidden
characters by its bytes alone, attribute values are normalized in runs,
an open element no longer keeps a copy of its tag name, a name without a
prefix is validated once instead of twice, and the bytes read are only
kept aside (for the text of a DOCTYPE) until the root element starts.

## Without events (`Parser::read` and `Handler`)

`Parser::next_event` returns each piece of the document as an owned
`Event`: a text is copied into a `String` of its own, a start tag's name
is copied for the event and once more for the parser, which needs it
until the end tag, and the event waits in a queue in case more text
follows it. A caller that builds something of its own from the document
pays for all of that and then throws it away.

`Parser::read` reads the same document and hands each piece to a
`Handler` instead: `start_element` gets a `StartTag` and `end_element` a
`NameRef`, both borrowed (names, prefixes and attribute values point into
the document, namespace URIs into the bindings in scope, and an attribute
value is copied only when normalizing it changes it, as with a reference
or a tab), `text` gets the text where the parser has it, and `event`
gets any other event (comments, processing instructions, CDATA sections,
the declarations and the bounds of entities), owned as before, with the
location of an external entity that starts. `TreeBuilder` is a handler,
and `parse_tree` and `parse_document` read with it; the XSLT engine's
reader of source documents is another, which leaves out stripped
whitespace on the way to the builder.

Two things differ from the events. A text that a character reference
or an entity reference splits comes in several calls of `text`, which
the handler joins as it needs (the tree builder joins all adjacent
text). And before an error, a handler may have been given a text that
`next_event` would not have returned. `tests/memory.rs` holds the two
roads to the same events, errors and trees.

The builder and the XSLT reader also keep the names they met last at
hand, 64 of them, each at a place made of the local name's length and
its first and last bytes: a document uses few names again and again,
and a name found there is not hashed.

Reading the 20 MB dictionary into a tree takes 2.65 thousand million
instructions this way, against 3.5 through events.

The parser itself keeps no owned copy of a tag either: the names of the
open elements sit one after the other in one string, each with the
length of its prefix and the place of its namespace among the bindings,
so an element costs no allocation of its own on this road. A handler
that needs an owned tag calls `StartTag::to_start_element` or
`NameRef::to_qname`. A start tag with attributes reuses the room of
the previous tag's vectors, and a tag that is a name alone needs none.

On the XMark benchmark document (scale 1, 100 MB), measured on one
machine, `quick-xml` alone reads about 490 MB/s. This road read 255 MB/s
with owned tags and `quick-xml` underneath, 290 MB/s with borrowed tags,
and about 385 MB/s with our own tokenizer.

On 26 December 2026, on another machine, the same document (three
readings each, `quick-xml` 0.43 at about 224 ms):

| Road | Before | After |
| --- | --- | --- |
| Stream, owned events (`Parser::new`, `next_event`) | 838 ms | 545 ms |
| Memory, owned events | 625 ms | 518 ms |
| Memory, `Handler` (`read`) | 306 ms | 270 ms |
| Streamed XSLT copying the document | 2.21 s | 1.50 s |

Streams moved from `quick-xml` to our tokenizer; a tag that is a simple
name alone and an end tag that is just the open element's name take a
short way; and an event waits in the queue only when more text may follow
it. The streaming XSLT executor reads with a `Handler` now, so text and
end tags are no longer copied for it. What is left between the first and
third rows is making the owned names, values and texts of the events.

Most of a document is plain: text with no carriage return, no `]`, no
control character and nothing near U+FFFE, and tags that are a name
alone. The parser sees that in one pass over the bytes of each. Such
text of an XML 1.0 document goes to the handler as it is, without the
character check, the search for `]]>` and the line-end normalization
each reading it once more; such a tag is not split into a name and
attributes; and a name of ASCII characters is tested byte by byte
against a table. With that, the dictionary takes 2.34 thousand million
instructions. A unit test holds the pass to the checks it stands for,
for every character.

## On several threads (`divide` module)

`divide::parse_tree_on(input, options, threads)` gives the tree
`parse_tree` gives, and reads a large document in parts side by side.
`divide::read_tree` is the same for a caller with a handler of its own
between the parser and the builder (`PartHandler`), as the XSLT source
reader has (`urdr_xslt::parse_source_on`). The caller says how many
threads it may use, this one among them; the threads are the standard
library's scoped threads, started for one document and ended with it.
`divide::threads_for(len)` says how many a document of `len` bytes can
use (one for each 256 KiB; below two the single reader reads it), for
a caller that has to take its threads from somebody: the server and the
XSLT runner take that many, less the one they are on, from the query
that asked for the document (decision `read-on-threads`).

In three steps:

1. A part begins at a start or end tag near its even share of the text.
   A quick search of each part for its tags (on its thread) says which
   start tags the part leaves open and how many elements it closes that
   it did not open; from that, in the order of the document, come the
   start tags of the elements open where each part begins.
2. Each part has a parser, a handler and a builder of its own. They are
   given the start tags of the open elements again, which puts them
   where a reader of the whole document is at that place (the open
   elements, the namespaces in scope, `xml:space`), and then the part.
3. The nodes each part made for the start tags read again are left out,
   the others follow the nodes of the parts before, and what a part
   added to an element that was already open is tied to that element.
   Each part's nodes are told where they lie on the part's own thread;
   the tables are then copied one after the other into one.

The single reader stays the measure of what is right, and whatever is
not a plain document read without trouble is left to it: a document
under half a megabyte, one that is not UTF-8 or declares XML 1.1, one
with a document type declaration (entities and attribute defaults would
have to be known to every part), and one in which any part meets an
error. `read_tree` then answers `None`, nothing of what the parts built
is used, and the caller reads the document with one parser, which
reports the error it always reported.

The search for tags is a guess: it reads no tag, and the place a part
begins at may lie in a comment that holds markup. Nothing is taken from
it on trust. The parser of a part knows which start tags it has read
and not closed, by their places in the document. A part was read
rightly if the part before it was, if that part's parser came to the
place this part begins at without an error (so the place lies between
two pieces of the document), and if the start tags this part was given
are the very ones that parser left open. A division that fails any of
this is given up. So a document written to defeat the division costs
one more reading of it, spread over the threads, and no more (the start
tags given to each part may be 16 KiB or an eighth of the part, not
longer, or the document is left to the single reader); each part is read under the limits
of `ParseOptions::limits`, and the depth of its elements counts the
open ones it was given.

In `urdr-xslt-run` on a machine of four cores, reading the 20 MB
dictionary takes 42 to 45 ms on four threads instead of 103 to 109 ms,
and 73 to 78 ms on two; on one thread nothing is divided and the time is
the single reader's. Of the time on four threads about a tenth goes to
finding the parts, a little over half to reading them and the rest to
joining the tables, which is copying the nodes of all parts but the
first, three quarters of 55 MB, behind those of the first on one thread.

The cost is memory while the document is read. The tables of the parts
exist beside the joined one until each is copied: with the system's
allocator, which gives a table back when it is freed, reading the
dictionary peaks at 101 MB instead of 87 MB. With mimalloc, which the
server uses and which keeps freed memory for a while, the process peaks
at 171 MB instead of 107 MB on four threads and at 139 MB on two. The
tree that is left is the same size. A caller that reads many documents
at once should count that against what it lets each read use.

Beside `quick-xml` 0.42, measured with the system's allocator on the
same machine, the fastest of seven readings in three rounds. `quick-xml`
hands out its events on one thread, with every name, attribute value
and text looked at; it checks no well-formedness or namespaces and
builds nothing. "Events" is our parser doing the same through a
`Handler`, with all its checks:

| Document | `quick-xml`, events | Events | Tree, one thread | Tree, two threads | Tree, four threads |
| --- | --- | --- | --- | --- | --- |
| Dictionary, 20 MB, 1.7 million nodes | 73 ms | 69 ms | 112 to 117 ms | 84 to 88 ms | 56 to 58 ms |
| TEI corpus, 20 MB | 29 ms | 16 ms | 23 to 25 ms | 16 to 19 ms | 8 to 14 ms |

So the tree of a large document is built on four threads in less time
than `quick-xml` takes to tokenize it on one. The parser alone on the
XMark document is measured [above](#without-events-parserread-and-handler).

`tests` in `divide.rs` hold the divided reader to the single one in two
to nine parts, node for node: on the documents of `testdata/fixtures`,
on every file of the conformance suite when it is there
(`URDR_XMLCONF_DIR`), on random well-formed documents and on random
pieces of markup.

## Lossless events (invariant 21, decision D16)

The XML standard tells every parser to tidy some things on the way in:
Windows line ends become `\n`, tabs and newlines in attribute values become
spaces, `&eacute;` becomes `é`. The tidied content is what queries see,
but Urdr also keeps the markup an editor wrote by hand, so a document can
be written back the way it came in:

| Written | Event |
|---|---|
| `&eacute;` in text | `StartEntity("eacute")`, `Text("é")`, `EndEntity("eacute")` |
| `x&eacute;y` in an attribute | `Attribute { value: "xéy", raw: Some("x&eacute;y") }` |
| `<![CDATA[a<b]]>` | `CData("a<b")`, not `Text` |
| `<!DOCTYPE r [ ... ]>` | `Doctype { name, public_id, system_id, internal_subset }` with the subset's text |
| `<a/>` | `StartElement { empty: true }`, then `EndElement` |
| an attribute from a DTD default | `Attribute { specified: false }` |

Processing instructions, comments, namespace declarations with their
prefixes and all whitespace inside the root element are reported as well.
Character references (`&#233;`) and the predefined entities (`&amp;`) are
not kept: they are ordinary escaping that any writer redoes.

## Hostile input

A database parses documents from people it may not trust, so the defaults
are safe:

- **External entities are never loaded** unless the caller passes an
  `EntityResolver`. A reference such as `<!ENTITY x SYSTEM
  "file:///etc/passwd">` ("XXE") then gives a `SkippedEntity("x")` event
  and reads nothing. The external DTD subset is not fetched either.
  `FileResolver` loads only relative paths inside one directory.
- **Entity bombs**: "billion laughs" nests entities so that a few hundred
  bytes expand to gigabytes. `Limits` caps expansions inside entities
  (100,000), the nesting of entities (40), and the total text expansion
  produces (64 MiB, or 10 times the document size if that is more).
  References written directly in the document are not counted, because
  each one costs input bytes; a TEI file full of `&eacute;` is fine.
- **Depth and size**: element nesting (1,024), attributes per element
  (10,000) and name length (64 KiB) are capped.

Each limit can be changed in `ParseOptions::limits`.

## XML 1.1

Documents are read as XML 1.0 by default, as XML 1.0 asks of a 1.0
processor, even when they declare `version="1.1"`. With
`ParseOptions::xml11` set, a document whose XML declaration says
`version="1.1"` is read by the XML 1.1 rules (this replaces decision D12,
which left XML 1.1 out; the maintainer chose to support it):

- NEL (U+0085) and LS (U+2028) are line ends, alone or after `\r`; they
  are normalized before the document is tokenized, so they count as
  white space inside tags too.
- Character references may name the C0 control characters (but not
  NUL); the restricted characters (C0 controls, U+007F to U+0084, U+0086
  to U+009F) cannot be written literally.
- A prefix can be undeclared (`xmlns:p=""`); the in-memory tree records
  it as a binding to the empty URI.
- External entities may be XML 1.0 or 1.1 and are read by the 1.1 rules.

Names are the same in both, since the fifth edition of XML 1.0 took over
the XML 1.1 name characters. The parser does not check that a 1.1
document is fully normalized (a "should" of XML 1.1).

## Not supported

- Validation against the DTD.
- UCS-4 and EBCDIC encodings.

## Tests

- `tests/xmlconf.rs` runs the W3C XML conformance suite (xmlts20130923),
  each case both as a stream and from memory:
  every XML 1.0 fifth-edition test, 1,974 in all, and separately, with
  `ParseOptions::xml11`, every XML 1.1 and Namespaces 1.1 test, 266 in
  all (their canonical form starts with the XML declaration and writes
  C0, C1, NEL and LS characters as references). Not-well-formed
  documents must be rejected, the others accepted, and where the suite
  gives the expected output in canonical form it must match. All pass,
  and the test requires all of them to.
  `scripts/fetch-xmlconf.sh` downloads the suite (from the npm package
  `xml-conformance-suite`, pinned by checksum, because w3.org refuses many
  automated clients) into `testdata/xmlconf/`; `scripts/fetch-testdata.sh`
  runs it too. `URDR_XMLCONF_DIR` and `URDR_REQUIRE_TESTDATA` work as for
  QT3 (`docs/testing/qt3.md`).
- `tests/memory.rs`: `Parser::from_bytes` against `Parser::new`, event
  by event with positions, document type and error: a document with
  every construct, each of its prefixes (a document cut anywhere), not
  well-formed documents, invalid UTF-8, byte order marks, other
  encodings, XML 1.1, the fixtures, and every document of the W3C suite
  (3,079 files, well-formed or not) with and without namespaces and with
  XML 1.1 on. For each of them, a handler (`Parser::read`) is given the
  same events and error, and the tree `parse_tree` builds with it is
  the tree built from the events: every node's kind, name, value, base
  URI and namespaces.
- `tests/security.rs`: billion laughs in content and attributes,
  quadratic blowup, recursive entities, XXE, resolver escapes, depth and
  attribute limits.
- `tests/roundtrip.rs`: the two real fixtures in `testdata/fixtures/` and
  a document with hand-made markup are parsed, written back from the
  events and parsed again with identical events.
- Fuzz target `xml_parser` (`fuzz/`), run for 10 minutes in the nightly
  workflow; it also holds `Parser::from_bytes` to the events and error of
  `Parser::new`.

## In-memory trees (`tree` module, P1-01)

`parse_tree` (or `TreeBuilder`, fed with events or used as the parser's
`Handler`) builds an immutable `Tree` that queries can walk: it
implements `urdr_xdm::TreeSource`. It is used for `fn:doc`,
`fn:parse-xml`, constructed nodes and test documents; stored documents
use the node store instead.

The nodes of a tree are one table, which doubles when it is full: that
copies the table each time, and leaves up to half of it touched and
unused (94 MB of the 276 MB the 20 MB dictionary took). A builder that
is told how far its parser has read (`TreeBuilder::progress`, which
`parse_tree`, `parse_document` and the XSLT source reader call) makes
room for the rest of the document at once when a table of 4,096 nodes
or more is nearly full: as many nodes for each byte to come as for the
bytes read, and an eighth more. The dictionary's tree then takes 180 MB.
`TreeBuilder::reserve` makes room for a known number of nodes, for a
caller that copies a tree. Room the allocator declines is not an error:
the table then doubles as before.

A node is 32 bytes and owns no memory of its own. The values of text
nodes, attributes, comments and processing instructions lie one after
another in blocks of 64 KiB that the tree holds, and a node says where
its value starts and how long it is; a value longer than a block has a
block to itself. The namespace declarations of the elements that have
any are in a table beside the nodes. So a node with a value costs no
allocation, and a tree is freed block by block instead of node by
node. With that the dictionary's tree took 128 MB instead of 180, and
building it 2.19 thousand million instructions instead of 2.34.

Two things make a node 32 bytes and not 48. A tree has each of its
names once, in a list of its own, and a node holds the place of its
name there: four bytes where a shared name took eight, and no count to
raise for every element and attribute read or copied. And three numbers
of a node say one thing of a document or element (its first child, its
first attribute and its namespace declarations) and another of every
other node (the block, start and length of its value), since no node
needs both. The first four names lie in the tree itself, so a small
tree has no list, and its builder looks through them instead of
keeping a table. A scan for a name (`next_below`) compares each of the
first 64 names of a tree once and then knows the nodes by the places of
their names. A builder that is given a name it already holds, as an
element constructor gives the name it was compiled with every time,
sees that by where the name lies and reads none of it. Reading the
dictionary takes 107 ms instead of 116, and the run that reads it has
107 MB at its peak instead of 137.

A small tree, such as an element a query constructs, pays for none of
this: the first block lies in the tree itself and starts at 64 bytes,
and a new `TreeBuilder::fragment` owns no memory until it is given a
node. Constructing a small element takes six allocations fewer than
before (`construct` in `urdr-evalbench`: 9,940 instructions for each
element instead of 10,364).

`Parser::entity_location` gives the location of the external entity
being read, and `TreeBuilder::event_of` notes it for the elements
written in the entity (a builder used as a `Handler` is told it with
the event that starts the entity): their base URI starts from
the entity's location instead of their parent's (XML Base, section 4.2).
A processing instruction at the top of an external entity has the
entity's location as its base URI too (XML Infoset, section 2.4); text
and comments take their parent's.
A builder fed with `TreeBuilder::event` alone, and a stored document,
know only the document's own base URI. `declared_encoding` reads the
encoding an XML or text declaration names at the start of some bytes,
for readers of text that may be XML.

A parsed tree is not validated, so its nodes are untyped: elements are
`xs:untyped`, attributes and text `xs:untypedAtomic`, and only `xml:id`
attributes are IDs. These are the `TreeSource` defaults
(`type_annotation`, `typed_value`, `nilled`, `is_id`, `is_idrefs`); a tree
built by schema validation overrides them (decision `type-annotations`).

The tree also answers three questions that spare a reader work, which
other trees leave at their `TreeSource` defaults. `string_value_ref`
lends the value of a text node, attribute, comment or processing
instruction, which the tree keeps as one string, so the reader need not
own a copy (`NodeHandle::string_value_cow` asks for it and falls back to
`string_value`). `declares_namespaces` is `false` for an element without
namespace declarations of its own: its in-scope namespaces are its
parent's, and a reader that has those need not walk up the tree for
them. The serializer uses both. `each_in_scope_namespace` gives a
visitor the bindings `in_scope_namespaces` lists, in the same order,
without making the list or copying a counted string: `xsl:copy` asks
this way for each element it copies, which is 1.8% of the instructions
of `odd2odd`.

Think of the tree as one long list of nodes in the order they appear in
the file: the document node, then each element followed by its attributes
and then its children. A node's key is its place in that list, so
"comes earlier in the document" is simply "has a smaller key", and every
node below an element sits between the element and its last descendant.

That is also how the tree finds the nodes below a node for the
`descendant` axes (`TreeSource::next_below`): it reads the list from the
node to its last descendant and gives the next node of the kind or the
name asked for, instead of going from each node to its first child, its
next sibling or back to its parent
([evaluation](../query/evaluation.md#evaluation-p1-03-decision-27)). It
reads a limited number of nodes for one question and says where it
stopped, so that a query looking for something rare in a large document
can still be cancelled.

The tree keeps what the XPath data model sees, not what the author typed:
entity references are expanded, CDATA sections become plain text,
neighbouring pieces of text are merged into one text node, and whitespace
outside the root element and the document type declaration are dropped.
Keeping the author's markup exactly (invariant 21) is the node store's
job. Namespace nodes are not stored as nodes; an element's in-scope
namespaces are worked out from the declarations on it and its ancestors,
and the namespace axis makes nodes from them when a query asks
(`NodeHandle::namespace_nodes`).
`xml:base` is resolved with a simplified rule (absolute URI, absolute path
or relative path) until the URI functions arrive in P1-05.
