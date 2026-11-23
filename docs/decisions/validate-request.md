# Clients check a text against its schema with `Validate`

Taken on 21 Nov 2026, for work package ST-08.

The Ratatoskr protocol gets `Validate`, which came with protocol 1.1. A
client sends a document's text, in pieces like `StoreDocument`, with the
path it would be stored at, and the server checks it against XML Schema
without storing anything. The schema is the one the request names, or
else the one the text's `xsi:schemaLocation`,
`xsi:noNamespaceSchemaLocation` or `xml-model` hint names. Paths resolve
against the document's path, and `/db/path` names a stored document of
any database (decision `schema-sources`); schemas on the web are
downloaded once from the sites the administrator lists (SA-08). The answer is one or more `ValidationReport` frames:
valid, invalid, or not checked with a note saying why, the schemas used,
and each issue with its constraint, its node's path and a message. A path
gives each step's position among same-named siblings, such as
`/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[2]/@n`,
so a client can find the line itself. Validating needs `read` on the
document's collection and on each schema; a schema that does not load
fails with `urdr:SCHM0001`.

Studio's XML editor uses it, after its own well-formedness check passes,
to list schema errors in Problems. Since a server older than 1.1 ends the
connection over a frame type it does not know, clients send `Validate`
only when the negotiated minor version is 1 or more.

Chosen, with the maintainer, over running validation through a query
(`validate { }`), which would put the text inside a query string and
mix the editor's checks with query errors. Issues name their node by
path rather than by line and column, which the parser does not keep for
nodes; paths need no change to the parser or the tree.

## Every schema language (protocol 1.7)

Added on 23 Nov 2026, approved by the maintainer ("All three, plus web
fetch"). From protocol 1.7 `Validate` checks each hint in its own
language: XML Schema, RELAX NG in XML or compact syntax with the
Schematron rules a grammar embeds, ISO Schematron, and DTD, all read
through the same sources (stored documents, or copies from listed
sites). A DOCTYPE with a system identifier, or with an internal subset
that declares elements, is a hint too; one that only declares entities
is not, since TEI files often carry one just for entities. The schema
document's own element wins over a hint's `schematypens`, as real
documents name an `.xsd` with RELAX NG's namespace.

Issues gain `language` and `severity`; Schematron checks marked as advice
(`role` `warning`, `warn`, `nonfatal`, `info`, `information`, as in
decision `schematron-validity`) are warnings and information and leave
the document valid. Every language reports paths in the form XSD gives
them, so a client finds nodes one way. A hint whose schema is not stored
no longer stops the others: they are checked, and the note names what
was left out. A Schematron rule that fails while it runs stops that
schema's check and is noted, not an error, so one bad rule does not hide
everything else while someone types.

The version is raised so clients can tell a server that checks only XSD
(before 1.7) from one that checks all four; the new fields are ignored
by older clients.
