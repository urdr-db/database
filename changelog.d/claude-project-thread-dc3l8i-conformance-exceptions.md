- `urdr-xq-exec`: `validate` looks in the schemas the host has loaded
  (`DynamicContext::validation_schemas`) when no in-scope schema
  declares the node, and uses them for `xsi:type`; names in the query
  still need `import schema` (decision `validate-host-schemas`).
- `urdr-qt3-runner`: QT3 environments' schemas are offered to `validate`
  that way. The XSLT runner offers `XSD_1.1` and answers
  `package_version_resolution` for the highest version. A new page,
  `docs/testing/conformance-exceptions.md`, lists the tests that still
  fail and every departure from the standards, with its reason.
