- `urdr-xml-validate`: `xs:include` and `xs:import` through a
  `SchemaResolver` the caller supplies (`xsd::load_with`), with chameleon
  includes, cycles read once, and the XML namespace's attributes built in
  (SA-01).
- `urdr-qt3-runner`: environment schemas may include and import other
  schema documents of the suite (SA-07).
