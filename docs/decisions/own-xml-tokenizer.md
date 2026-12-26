# Our own tokenizer for XML in memory

Taken on 27 Nov 2026 (Martin), after the nightly parse benchmark of
26 Nov showed `urdr-xml-parse` at about a fifth of `quick-xml`'s speed.

A document held in memory as UTF-8 (`Parser::from_bytes`, which
`parse_tree`, `parse_document` and the XSLT readers use) is cut into
markup and text by our own tokenizer (`src/tokenize.rs`), not by
`quick-xml`. It is written in safe Rust: no `unsafe` of its own, and the
markup is found with `memchr`, whose SIMD search keeps its `unsafe`
inside that crate. UTF-8 is checked once for the whole document instead
of once per piece.

The tokenizer gives exactly the pieces, positions and errors that
`quick-xml`'s reader gives with the parser's settings, so the parser's
own checks, and what it accepts and rejects, do not change. Unit tests
hold the two to that over every file of the XML conformance suite and
random documents, and the conformance test runs every case both through
a stream and from memory, requiring all of them to pass.

Since 26 Dec 2026 streams (`Parser::new`), other encodings, XML 1.1
documents and the replacement text of entities are cut by the same
tokenizer, in a sliding window. `quick-xml` stays a dependency for its
error types, and as the reader the tests hold the tokenizer to.

The options were weighed with Martin: keeping `quick-xml` and only
making the layer above it copy less (about half the gain), our own
tokenizer in safe Rust (this decision), or our own tokenizer with
hand-written `unsafe` SIMD, an estimated 20 to 40% more on top, refused
for now because a memory-safety bug in code that reads untrusted
documents could let a crafted document crash or take over the server.

Updates decision D11 of `docs/xml/parser.md` (tokenizing by
`quick-xml`).
