- `urdr-xslt`: `Entry::Mode` can name the unnamed mode
  (`Q{http://www.w3.org/1999/XSL/Transform}unnamed`); the default mode is
  always an eligible initial mode; in a package, a mode only
  `xsl:apply-templates` names is private (`XTDE0045`) (X-05).
- `urdr-xslt`: `xsl:merge-key` accepts a computed `collation` (X-05).
- `urdr-xslt`: `warning-on-no-match` and `warning-on-multiple-match`
  report warnings through `Messages::take_warnings` (X-05).
- `urdr-xslt`: a static variable with a `visibility` other than
  `private` is `XTSE0020` (X-05).
- `urdr-xslt`: a stylesheet function named like the constructor function
  of a schema type is `XTSE0770` (X-05).
