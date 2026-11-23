# Index administration from every tool

Taken on 23 Nov 2026 by Martin.

Range indexes and a collection's value index can be managed from every tool, not only from Rust programs that embed Urdr. Protocol 1.10 adds three requests, in the same shape as the full-text ones:

- `CreateRangeIndex` and `DropRangeIndex` declare and drop a range index: a target path and typed key fields, each with an optional collation for text. `ListIndexes` lists range indexes too, with a target written so that it declares the same index again.
- `SetCollectionSettings` turns a collection's value index off or on after it was created.

All three need `manage` on the collection, as full-text indexes do. Turning the value index off takes effect at once, and its entries are dropped at the next value index build. Turning it on marks the index as deferred, as a bulk import does (decision `bulk-import`): it is built at once when the user also has `manage` on the database, since the build pauses writes to the whole database, and otherwise when the database has been idle for five minutes or next opens.

The Rust and TypeScript clients, the shell (`\create-range-index`, `\drop-range-index`, `\value-index`, and `\create-fulltext-index` and `\drop-fulltext-index`, which the shell lacked) and Studio's index screen offer all of it. The HTTP API does not: administration stays out of it (decision `http-scope`).

The collection collation setting (`CollectionSettings::collation`) is not exposed: it is stored, but no index or query reads it. Range index fields carry their own collation, which works.

Chosen over one `ManageIndexes` request with actions (two styles next to the full-text requests), over declaring indexes from XQuery (makes catalog administration part of the query language, which `list-indexes` rejected), over `manage` on the database or administrators only (stricter than full-text indexes for no reason), and over building a re-enabled value index at once for any collection manager (lets them pause writes to the whole database).
