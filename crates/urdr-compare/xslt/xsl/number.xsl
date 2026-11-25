<?xml version="1.0" encoding="UTF-8"?>
<!-- Numbers quotes across the corpus (level="any") and paragraphs within
     each div (level="multiple"), as editions number notes and sections. -->
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
  xpath-default-namespace="http://www.tei-c.org/ns/1.0">
  <xsl:output method="xml" indent="no"/>
  <xsl:template match="/">
    <numbers>
      <xsl:apply-templates select="//quote | //div/p"/>
    </numbers>
  </xsl:template>
  <xsl:template match="quote">
    <q><xsl:number level="any"/></q>
  </xsl:template>
  <xsl:template match="div/p">
    <p><xsl:number level="multiple" count="TEI | div | p" format="1.1.1"/></p>
  </xsl:template>
</xsl:stylesheet>
