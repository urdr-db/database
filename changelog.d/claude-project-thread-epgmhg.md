- `urdr-xq-syntax`: count each descent through the operator levels as
  four units of the nesting limit, so the deepest query the parser accepts
  fits a 2 MiB stack in release builds. Before, about 200 nested
  parentheses overflowed the stack and aborted the process (security
  baseline finding H1).
- `urdr-server`: run on threads with a 16 MiB stack
  (`QUERY_THREAD_STACK`), so deeply nested queries also fit in debug
  builds and the evaluator has headroom.
