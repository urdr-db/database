- `urdr-xml-parse`: a parsed tree gives a visitor the in-scope namespaces of an element without
  building the list (`TreeSource::each_in_scope_namespace`), which `xsl:copy` asks for with every
  element it copies: `odd2odd` runs 3.98 thousand million instructions instead of 4.05 (X-02).
