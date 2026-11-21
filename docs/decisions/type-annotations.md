# Type annotations

Taken on 21 Nov 2026.

A node validated against a schema links to its type itself, not to the
type's name (`urdr_xdm::TypeAnnotation`). Built-in types are variants of
the enum; schema-defined types are objects behind the small
`urdr_xdm::SchemaType` trait, which gives the type's name, its base type
and whether it is simple. So a validated node can be checked anywhere,
also outside the query that validated it, as QT3 environments and the
server reuse validated documents across queries, and anonymous types need
no made-up names. Two schema types are the same type only when they are
the same object.

`TreeSource` gives every node its annotation, typed value, `nilled`,
`is-id` and `is-idrefs`, with defaults that describe a tree nobody
validated, so the node store and other trees change nothing (package
SA-04 of `docs/work-packages/schema.md`).

The alternative was for nodes to carry only the type's name and have
checks look it up in the query's schema.
