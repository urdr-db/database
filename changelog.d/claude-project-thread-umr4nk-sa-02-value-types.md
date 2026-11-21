- `urdr-xdm`: atomic values can link to a schema-defined atomic type
  (`AtomicValue::schema_type`, `SchemaTypeId`), a small number into a
  process-wide list, so values stay 40 bytes (SA-02).
- `urdr-xml-validate`: values validated against a user-defined atomic
  type link to it; list items to the item type, union values to the
  member type that accepted them (SA-02).
