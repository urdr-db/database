- `urdr-engine`: schema downloads keep to their time limit on Windows. The
  read and write timeouts are now also set on the connection itself, not
  only on a cloned handle, which Windows does not share them with.
