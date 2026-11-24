- `urdr-xml-parse`, `urdr-bench`, `urdr-difftest`, `urdr-qt3-runner`,
  `urdr-compare`: move to quick-xml 0.42, which hands out text as UTF-8
  strings; invalid UTF-8 is still reported as an encoding error.
- `urdr-security`, `urdr-http-api`, `urdr-engine`, `urdr-server`: move to
  getrandom 0.4, base64 0.23 and toml 1.2; criterion 0.8 for benchmarks.
