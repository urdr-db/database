<?xml version="1.0" encoding="UTF-8"?>
<!-- Resolves every cross-reference (xr/@href = "entry.subEntry") through
     xsl:key, and looks every entry up by its search form. -->
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="xml" indent="yes"/>
  <xsl:key name="sub" match="subEntry" use="../@num || '.' || @num"/>
  <xsl:key name="search" match="entry" use="@search"/>
  <xsl:template match="/">
    <refs>
      <xsl:for-each select="//xr[@href]">
        <xsl:variable name="target" select="key('sub', normalize-space(@href))"/>
        <ref href="{@href}" targets="{count($target)}" first="{($target//lemma)[1] => normalize-space()}"/>
      </xsl:for-each>
      <xsl:for-each select="//entry">
        <same search="{@search}" count="{count(key('search', @search))}"/>
      </xsl:for-each>
    </refs>
  </xsl:template>
</xsl:stylesheet>
