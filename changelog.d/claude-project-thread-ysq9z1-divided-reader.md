- `urdr-xml-parse`: a large document held in memory can be read on several threads
  (`divide::parse_tree_on`, and `divide::read_tree` for a caller with a handler of its own). The
  document is cut at tags into parts, each part is read into a table of nodes on a thread of its own,
  and the tables are joined into the tree the single reader builds, node for node. The caller says
  how many threads it may use. A document under half a megabyte, one that is not UTF-8, one with a
  document type declaration and one with any error is read by the single reader as before, with the
  same error. Reading a 20 MB dictionary takes 42 to 45 ms on four threads instead of 103 to 109 ms,
  and the process peaks at 171 MB instead of 107 MB while it does (X-02).
- `urdr-xslt`: `parse_source_on` reads the source of a transformation that way, stripping whitespace
  as `parse_source` does (X-02).
- `urdr-compare`: `urdr-xslt-run` reads the source document on the threads of its `--cores` (X-02).
