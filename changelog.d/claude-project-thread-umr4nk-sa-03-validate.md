- `urdr-xml-validate`: validate documents against an XSD schema with
  `xsd::validate`, which gives a typed tree: type annotations, typed
  values, `nilled`, `is-id` and `is-idrefs` per node; content models,
  built-in and list values, attributes, `xsi:nil`, abstract types and
  XSD 1.1 IDs (SA-03, first part, schema slice).
- `urdr-xdm`: `TreeSource::typed_value` returns `None` for nodes without
  a typed value, such as elements with element-only content (SA-04).
