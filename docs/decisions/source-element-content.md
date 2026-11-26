# Whitespace in DTD element content is left out of stylesheet inputs

Taken on 26 Nov 2026, for work package X-05. Proposed to the maintainer
in the project thread as following from decision
[`schema-types-in-memory`](schema-types-in-memory.md).

When a document is parsed as input to a transformation
(`urdr_xslt::parse_source`, and the streaming executor reading a file or
another byte stream), whitespace-only text in an element whose type the
document's DTD declares with element content, such as
`<!ELEMENT list (item*)>`, is left out, whatever `xsl:strip-space` and
`xsl:preserve-space` say. `xml:space="preserve"` keeps it. XSLT 3.0
section 4.3.1 notes that this is what happens in practice when a tree is
built from an Infoset, and tests of the XSLT 3.0 suite count on it
(`number-4501`).

Nothing else changes. Queries (`fn:doc`, `fn:parse-xml`) and stored documents keep
every character, so stored documents still round-trip exactly
(invariant 21); a stored document carries no DTD, so a transformation
that reads one from the database sees the whitespace it was stored
with, unless its own `xsl:strip-space` removes it (decision
[`strip-space-read-documents`](strip-space-read-documents.md)).
The alternative, dropping the whitespace wherever a document is parsed,
would have changed what the database stores.

`system-property('xsl:supports-streaming')` answers `yes` since the same
day, by the maintainer's choice: streamed modes run in the streaming
executor (decision [`xslt-streaming-executor`](xslt-streaming-executor.md)),
and `docs/xslt.md` lists the constructs that still read the whole
document.
