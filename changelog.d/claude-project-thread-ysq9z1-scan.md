- `urdr-xdm`, `urdr-xml-parse`, `urdr-xq-exec`: the `descendant` and `descendant-or-self` axes
  of a parsed or constructed tree no longer go from node to node. The tree keeps its nodes in
  document order and finds the next node of a kind or a name below a node itself
  (`TreeSource::next_below`, `TreeSource::scans`), reading a limited number of nodes for one
  question so that a query can still be cancelled. An element reached on `//*` costs 383
  instructions instead of 780 (X-02).
- `urdr-xslt`: the index of an `xsl:key` whose patterns name up to eight element names is built
  from one descendant step for each name instead of a test of every element (X-02).
