- `urdr-xml-parse`: add an immutable in-memory XDM tree built from parser
  events, implementing `TreeSource` (P1-01, slice 1).
- `urdr-xml-serialize`: add the `xml` and `json` output methods and a
  Canonical XML 1.1 writer; JSON writes attributes as their value (P1-04,
  slice 1).
- `urdr-xq-plan`: lower analyzed queries to logical plans for paths,
  predicates and comparisons, merge `//` steps, and print `EXPLAIN` text
  (P1-02, slice 1).
- `urdr-xq-exec`: evaluate plans as lazy pull-based iterators on any
  `TreeSource`, with every axis but `namespace` (P1-03, slice 1).
