<?xml version="1.0" encoding="UTF-8"?>
<!-- Counts and summarizes a large document in one streaming pass
     (Saxon-HE runs it without streaming). -->
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:mode streamable="yes" on-no-match="shallow-skip"/>
  <xsl:output method="xml" indent="yes"/>
  <xsl:template match="/">
    <summary>
      <xsl:apply-templates/>
    </summary>
  </xsl:template>
  <xsl:template match="entry">
    <e search="{@search}"/>
  </xsl:template>
</xsl:stylesheet>
