- `urdr-xq-plan`: lowering a query takes far less stack per nesting level.
  The deepest query the parser accepts is planned with 0.6 MB of stack
  instead of 3.2 MB, which overflowed a default thread's stack (2 MB
  instead of 28.6 MB in a debug build), and deeply nested XQuery compiled
  from XSLT has room (P1-02).
