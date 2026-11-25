<?xml version="1.0" encoding="UTF-8"?>
<!-- Groups every lemma by its first letter, then by usage label, with counts. -->
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
  xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs">
  <xsl:output method="xml" indent="yes"/>
  <xsl:template match="/">
    <index>
      <xsl:for-each-group select="//lemma" group-by="lower-case(substring(normalize-space(string-join(text(), '')), 1, 1))">
        <xsl:sort select="current-grouping-key()"/>
        <letter key="{current-grouping-key()}" count="{count(current-group())}">
          <xsl:for-each-group select="current-group()" group-by="string((usg, '-')[1])">
            <xsl:sort select="count(current-group())" order="descending"/>
            <xsl:sort select="current-grouping-key()"/>
            <usage label="{normalize-space(current-grouping-key())}" count="{count(current-group())}"/>
          </xsl:for-each-group>
        </letter>
      </xsl:for-each-group>
      <xsl:for-each-group select="//form" group-adjacent="count(lemma)">
        <xsl:if test="position() le 5">
          <run lemmas="{current-grouping-key()}" forms="{count(current-group())}"/>
        </xsl:if>
      </xsl:for-each-group>
    </index>
  </xsl:template>
</xsl:stylesheet>
