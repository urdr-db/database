<?xml version="1.0" encoding="UTF-8"?>
<!-- Sorts every lemma alphabetically, and entries by their number of forms. -->
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="xml" indent="yes"/>
  <xsl:template match="/">
    <sorted>
      <lemmas>
        <xsl:for-each select="//lemma">
          <xsl:sort select="normalize-space(string-join(text(), ''))"/>
          <l><xsl:value-of select="normalize-space(string-join(text(), ''))"/></l>
        </xsl:for-each>
      </lemmas>
      <entries>
        <xsl:for-each select="//entry">
          <xsl:sort select="count(.//form)" data-type="number" order="descending"/>
          <xsl:sort select="@search"/>
          <e search="{@search}" forms="{count(.//form)}"/>
        </xsl:for-each>
      </entries>
    </sorted>
  </xsl:template>
</xsl:stylesheet>
