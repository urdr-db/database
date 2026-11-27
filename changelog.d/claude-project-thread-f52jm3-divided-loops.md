- `urdr-xq-exec`: a host may let a query use several threads
  (`DynamicContext::cores`, off by default; decision `query-cores`).
  The turns of a `for` loop over a variable's value, which is how the
  XSLT processor writes `xsl:apply-templates` and `xsl:for-each`, then
  run on up to that many threads when they take long enough. The items,
  the traces and messages with their order, the error of a query that
  fails, the names `fn:generate-id` gives and the order of nodes are the
  same for every number of threads at every run. The TEI Lite guidelines
  to HTML take 5.6 s on one thread and 2.8 s on four. No tool or server
  setting asks for it yet (follows P1-05).
- `urdr-xq-functions`: a regular expression one thread compiled is not
  compiled again by another thread.
