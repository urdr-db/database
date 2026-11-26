- `urdr-xq-plan`, `urdr-xq-exec`: a `typeswitch` that begins with four or more cases for single
  elements by name (`case element(tei:p) return ...`) finds the case of an element in a table
  of those names instead of trying the cases in order, and the result of a case is built in
  place into the node under construction (X-02).
- `urdr-xslt`: a mode with many rules naming elements chooses among them with such a
  `typeswitch` and a direct call instead of a map of function items: the `templates` workload
  runs 15% faster (X-02).
