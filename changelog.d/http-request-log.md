- `urdr-server`: HTTP API requests are written to the server's request log
  (protocol 1.11, `ServerLogEntry.transport`, `http_method`, `http_path` and
  `http_status`), each as the Ratatoskr request that does the same
  (decision `http-scope`). `@urdr/client` reads the new fields.
- `urdr-shell`: `\log` shows an HTTP API request's method, path and status.
