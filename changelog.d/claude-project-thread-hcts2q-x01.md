- `urdr-xslt`: read XSLT 3.0 stylesheets: modules with `use-when`, static
  parameters and variables, shadow attributes, includes and imports with
  precedence, forwards- and backwards-compatible modes, and static errors
  with W3C codes for every element, attribute, expression, pattern and
  attribute value template (X-01, decision `xslt-shared-engine`).
- `urdr-qt3-runner`: the `urdr-xslt30` runner compiles each test's
  stylesheet with `urdr-xslt` and passes tests that expect static errors
  (X-01).
- `urdr-xq-syntax`: `parse_expr_in` and `parse_sequence_type_in` parse a
  range of a larger text, so spans point into it (X-01).
- `urdr-xml-parse`: `Parser::position` gives the byte offset reached (X-01).
