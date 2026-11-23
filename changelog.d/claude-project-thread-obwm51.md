- `urdr-xml-validate`: the validated tree leaves out the whitespace between
  the children of element-only content, as construction from a PSVI does
  (SA-06).
- `urdr-xq-functions`: `fn:string-length` and `fn:normalize-space` with an
  argument atomize it, so element-only content raises `FOTY0012`; the forms
  without an argument, also as `#0` function items, take `fn:string(.)`
  (SA-06).
