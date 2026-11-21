- `urdr-xq-functions`: `fn:matches`, `fn:replace`, `fn:tokenize` and
  `fn:analyze-string` reuse the last 64 patterns each thread compiled
  instead of compiling the pattern again for every call. A phrase lookup
  that cleans each text node with `replace(., '[^\p{L}\p{N}]+', ' ')`
  spent over 90% of its time compiling that pattern.
