<?xml version="1.0" encoding="UTF-8"?>
<!-- A small TEI-to-HTML stylesheet: many match patterns, modes and
     attribute value templates over a whole corpus. -->
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
  xmlns="http://www.w3.org/1999/xhtml"
  xpath-default-namespace="http://www.tei-c.org/ns/1.0">
  <xsl:output method="html" html-version="5" indent="no"/>
  <xsl:template match="/">
    <html><head><title>Corpus</title></head>
      <body>
        <nav><ul><xsl:apply-templates select="//TEI" mode="toc"/></ul></nav>
        <xsl:apply-templates/>
      </body>
    </html>
  </xsl:template>
  <xsl:template match="TEI" mode="toc">
    <li><a href="#t{position()}"><xsl:value-of select="teiHeader//title[1]"/></a></li>
  </xsl:template>
  <xsl:template match="TEI">
    <article id="t{position()}"><xsl:apply-templates/></article>
  </xsl:template>
  <xsl:template match="teiHeader">
    <header>
      <h1><xsl:value-of select=".//titleStmt/title[@xml:lang='eng']"/></h1>
      <p class="authors"><xsl:value-of select=".//titleStmt/author/name[@xml:lang='eng']" separator=", "/></p>
    </header>
  </xsl:template>
  <xsl:template match="div"><section class="{(@type, 'div')[1]}"><xsl:apply-templates/></section></xsl:template>
  <xsl:template match="head"><h2><xsl:apply-templates/></h2></xsl:template>
  <xsl:template match="p"><p><xsl:apply-templates/></p></xsl:template>
  <xsl:template match="quote"><q><xsl:apply-templates/></q></xsl:template>
  <xsl:template match="name[@type]"><span class="name {@type}"><xsl:apply-templates/></span></xsl:template>
  <xsl:template match="term"><dfn><xsl:apply-templates/></dfn></xsl:template>
  <xsl:template match="pb"><span class="pb" data-n="{@n}">[<xsl:value-of select="@n"/>]</span></xsl:template>
  <xsl:template match="*"><span class="{local-name()}"><xsl:apply-templates/></span></xsl:template>
</xsl:stylesheet>
