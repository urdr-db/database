- `urdr-xslt`: `xsl:key` lookups use an index built once per tree instead of
  reading the whole tree on every `key()` call (X-02). TEI's ODD stylesheets
  (`odd2odd.xsl` on TEI Lite) finish in about 24 seconds instead of not
  finishing in ten minutes.
