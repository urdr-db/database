# Unparsed entities are read with functions in `urn:urdr`

Taken on 24 Nov 2026 by Martin, for work package X-04.

XSLT's `fn:unparsed-entity-uri` and `fn:unparsed-entity-public-id` read
the unparsed entities a document's DTD declares (`<!ENTITY name SYSTEM
"..." NDATA notation>`). XDM keeps them in the `unparsed-entities`
property of the document node. The shared engine offers them as two
public functions in `urn:urdr`, the namespace Urdr's own functions use:

- `urdr:unparsed-entity-uri($name as xs:string, $node as node()) as
  xs:anyURI`: the system identifier, made absolute against the base URI
  of the entity that declares it;
- `urdr:unparsed-entity-public-id($name as xs:string, $node as node()) as
  xs:string`: the public identifier.

Both look at the document `$node` is in. For a name the DTD does not
declare, an entity without a public identifier, or a tree whose root is
not a document node, they give a zero-length value. When a name is
declared more than once, the first declaration wins, as XML 1.0 (section
4.2) says.

The in-memory tree (`urdr-xml-parse`) keeps the unparsed entities of
documents read by `fn:doc`, `fn:parse-xml` and the XSLT source loaders.
Stored documents keep no DTD, so for them both functions give
zero-length values; changing that would change the node store's format.

`urdr-xslt` turns the XSLT functions into calls to these, after the
checks XSLT adds: `XTDE1370` and `XTDE1380` when there is no context
node or the root is not a document node.

The alternative was a private namespace only generated stylesheet code
could call. The public functions follow `xpath:evaluate` and are useful
to queries over parsed files as well.
