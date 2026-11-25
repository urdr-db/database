- `urdr-xslt`: report circular accumulators (`XTDE3400`) and keys (`XTDE0640`)
  as errors instead of running out of stack, skip local variables nothing
  refers to, and clear the current template rule inside `xsl:copy` with
  `select` (`XTDE0560`) (X-05).
- `urdr-xq-exec`: add `urdr:guard($key, $code, $f)`, which raises `$code`
  when a call with the same key is already being evaluated (X-05).
