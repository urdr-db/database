# Clients list indexes with `ListIndexes`

Taken on 21 Nov 2026, for work package ST-06.

The Ratatoskr protocol gets `ListIndexes`, which needs `read` on each
collection it reports. For one collection, or for every collection of a
database the user may read, the server answers with `IndexList` frames:
whether the collection keeps a value index, whether a bulk import deferred
it, and each full-text index with its name and definition in the same
terms `CreateFullTextIndex` takes. `inline` lists what was added to the
default TEI list, or the whole list with `replace_inline` when the defaults
were replaced. Range indexes are not listed, since the protocol cannot yet
declare them. Studio's index screen uses it, and the shell shows the same
with `\indexes`.

Chosen, with the maintainer, over Studio reading an index catalog through
a query, which would make catalog layout part of the query language, and
over Studio remembering what it created, which misses indexes made by the
shell, other clients or imports.
