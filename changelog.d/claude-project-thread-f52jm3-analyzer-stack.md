- `urdr-xq-analyze`: analyzing a query takes about a tenth of the stack per
  nesting level in a debug build (2 to 4 KB instead of 27 to 40 KB), so
  deeply nested XQuery, such as what XSLT compiles to, is analyzed on a
  2 MiB test thread, and the deepest query the parser accepts takes
  1.4 MiB at most instead of 14.9 MiB (P0-10b).
