# User type values

Taken on 21 Nov 2026.

An atomic value validated against a schema-defined atomic type (a
"short string" restricting `xs:string`, say) remembers that type, beside
its nearest built-in type. `AtomicValue::type_annotation` still gives the
built-in type, which decides how the value compares, sorts and casts, so
code that only knows built-in types keeps working;
`AtomicValue::schema_type` and `AtomicValue::annotation` give the
schema-defined type, for `instance of` and the like.

The link is a small number (`urdr_xdm::SchemaTypeId`) into a process-wide
list of schema-defined atomic types, filled when a schema is compiled.
Values stay 40 bytes, as large as values of built-in types, so queries
that use no schema pay nothing. A type's place in the list is freed when
the type is no longer used (see the change below).

The alternatives were to open up the closed list of built-in types
(`AtomicType`) to user types, to let only nodes know the schema type, or
to put a pointer to the type in every value, which would have made every
value 48 bytes.

**Changed on 24 Nov 2026** (security review finding L7): the list no
longer only grows. Schemas are cached, but a user who can make the server
compile many different schemas (by validating, or by importing schemas in
queries) could grow it without end. The list now only points at each type,
and a type's place is freed when the type is dropped, for a later type.
A validated node holds its type, and each type holds the types its values
can come from (a list's item type, a union's members, a complex type's
simple content), so validated documents keep their values' types. A
number also counts how often its place was reused, so a value that
outlives its type never finds another type there; it falls back to its
built-in type. At most 1,048,575 schema-defined atomic types can be in
use at once; compiling more fails with an error instead.
