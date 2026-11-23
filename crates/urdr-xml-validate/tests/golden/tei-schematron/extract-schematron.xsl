<xsl:stylesheet version="2.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
  xmlns:sch="http://purl.oclc.org/dsdl/schematron">
  <xsl:template match="/">
    <sch:schema queryBinding="{((//sch:schema/@queryBinding)[1], 'xslt2')[1]}">
      <xsl:apply-templates select="*/*" mode="gather"/>
    </sch:schema>
  </xsl:template>
  <xsl:template match="sch:ns|sch:pattern|sch:let|sch:phase|sch:diagnostics|sch:properties" mode="gather">
    <xsl:copy-of select="."/>
  </xsl:template>
  <xsl:template match="sch:schema" mode="gather"><xsl:apply-templates select="*" mode="gather"/></xsl:template>
  <xsl:template match="sch:*" mode="gather"/>
  <xsl:template match="*" mode="gather"><xsl:apply-templates select="*" mode="gather"/></xsl:template>
</xsl:stylesheet>
