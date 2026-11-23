- `urdr-xq-plan`, `urdr-xq-exec`: the pragma `(# urdr:xpath1-compatibility yes #) { … }`
  (or `no`) turns XPath 1.0 compatibility mode on or off for one expression. `urdr-xslt`
  uses it for elements whose `[xsl:]version` differs from the stylesheet's, so a
  `version="1.0"` instruction in a 2.0 stylesheet follows the XPath 1.0 rules
  (QT3 `fn-transform-72`).
