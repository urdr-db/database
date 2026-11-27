- `urdr-xq-syntax`: the parser keeps the tokens it read last instead of reading a token again each
  time it looks ahead; parsing the expressions of the TEI to HTML stylesheets takes 38% fewer
  instructions, with the same trees and the same error places (X-02).
- `urdr-xslt`: a piece of generated query text is parsed once for a stylesheet, not once for each
  instruction that uses it (X-02).
