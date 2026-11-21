- `urdr-xq-plan`: `//T[p]` stays a child step when `p` calls
  `fn:position` or `fn:last`; `group by` keys name the last binding of
  their variable, and a declared key type applies to the atomized key
  (P1-05).
- `urdr-xq-exec`: `for ... allowing empty` checks the declared type
  against the empty sequence, and `DynamicContext::default_language` sets
  `fn:default-language` (P1-05).
- `urdr-xq-syntax`: a `processing-instruction("...")` test normalizes the
  string's spaces and raises `XPTY0004` if it is not an NCName;
  `declare base-uri` collapses whitespace (P1-05).
- `urdr-qt3-runner`: an environment namespace with an empty prefix sets the
  default element namespace, and a `default-language` dependency sets the
  default language (P1-05).
