- `urdr-xq-exec`: `declare copy-namespaces no-inherit` is honoured; an
  element built in an enclosed expression sees the namespace declarations
  of enclosing direct constructors; a nested element does not inherit the
  bindings namespace fixup made for its parent; a namespace node that
  conflicts with the element's name renames it or raises `XQDY0102`;
  `xml:id` values are whitespace-collapsed (P1-05).
- `urdr-xq-plan`: element constructors carry the namespace declarations of
  their enclosing direct constructors (P1-05).
- `urdr-xml-parse`: `TreeBuilder::rename_open` renames the element just
  opened (P1-05).
