- `urdr-xslt`: `disable-output-escaping="yes"` on `xsl:text` and
  `xsl:value-of` writes the text without escaping, outside temporary
  output state; `CompileOptions::ignore_disable_output_escaping` turns
  it off. Text nodes carry the mark (`urdr:unescaped-text`,
  `TreeSource::escaping_disabled`), and the serializer writes marked
  text as it is (decision `disable-output-escaping`, X-05).
