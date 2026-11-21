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
that use no schema pay nothing. The list only grows: every compiled
schema's atomic types stay in it until the process ends, which is bounded
because schemas are compiled once and cached.

The alternatives were to open up the closed list of built-in types
(`AtomicType`) to user types, to let only nodes know the schema type, or
to put a pointer to the type in every value, which would have made every
value 48 bytes.
