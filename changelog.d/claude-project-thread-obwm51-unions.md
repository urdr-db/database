- `urdr-xq-plan`: casts to union types return a value of a member type
  unchanged and keep a QName's own namespace; constructor functions of
  schema simple types are function items (`t:T#1`, `fn:function-lookup`)
  with their signatures; unions are subtypes of types that admit all
  their members, in function types too; `schema-element()` accepts the
  member types of a pure union; namespace-sensitive unions and lists
  refuse untyped values (`XPTY0117`) (SA-06).
