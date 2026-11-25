- `urdr-collation`: the UCA parameter `backwards=yes` (accents compared
  from the end, as in Canadian French) for the root order, English and
  French (X-05).
- `urdr-xq-functions`: `fn:parse-xml` reads external entities and the
  external DTD subset as the host gives resources to `fn:unparsed-text`,
  and parses without them when it cannot (X-05).
- `urdr-xdm`: dates and times hold years up to 4,294,967,295 (2^32 - 1),
  so arithmetic past year 2,147,483,647 no longer fails with `FODT0001`
  (X-05).
- `urdr-xq-analyze`: `instance of`, `treat as`, `cast as` and
  `castable as` check their type before their operand, so the type's
  error is the one reported (X-05).
