# Clients list resources with protocol requests

Taken on 21 Nov 2026, for work package ST-01.

The Ratatoskr protocol gets two requests that list what a user may see:
`ListDatabases` gives the databases, and `ListCollection` gives the
sub-collections and the documents directly in one collection, or the
top-level collections of a database. Both answer with `ResourceList`
frames. They follow the engine's existing listing, the same the HTTP API
serves, so a user sees only what they may read. A tree is built by opening
one collection at a time, which keeps each answer small for collections
with many thousands of documents.

Chosen over listing through the HTTP API (a second connection and login,
and nothing to list with when a server turns the HTTP API off) and over
listing with `uri-collection()` queries (empty databases and collections
cannot be seen, and sizes and dates are missing).
