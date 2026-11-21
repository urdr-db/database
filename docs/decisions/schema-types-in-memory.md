# Schema types in memory only

Taken on 21 Nov 2026.

Type annotations from schema validation exist only in memory: on the
result of a `validate` expression, and on documents a query or test
validates when it loads them. Stored documents keep no annotations, and
the node store's on-disk format does not change for schema awareness. A
collection may still require documents to be valid when they are stored
(package SA-08 of `docs/work-packages/schema.md`), but the stored nodes stay untyped (`xs:untyped`).

Storing annotations would change the on-disk format, take space in every
node, and need every document relabelled when a schema changes.
Revalidating a document each time it is read would avoid the format
change but slow every read and rule out reading documents in part
(decision `partial-reads`). Either can be reconsidered if real queries on
stored data need types without `validate`.

Validation can add default attributes and drop whitespace in element-only
content; since stored documents are not replaced by their validated form,
they still round-trip exactly (invariant 21).
