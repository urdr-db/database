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
