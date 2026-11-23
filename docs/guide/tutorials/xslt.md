# Tutorial: turn the letters into web pages with XSLT

**XSLT** is a language for turning XML into something else, most often
HTML. A **stylesheet** is a set of rules: "when you meet a `persName`,
write a `span`", and so on. Urdr runs stylesheets on the server, next to
the data. This tutorial writes a stylesheet that shows one letter of the
[TEI corpus](tei-corpus.md) as a web page, then a second one that builds
a small static site with a page per letter and a contents page.

You need the `edition` database from the
[TEI corpus tutorial](tei-corpus.md).

## 1. A stylesheet for one letter

Paste this into the terminal, in the folder that holds `urdr-data`:

```sh
mkdir -p xsl
cat > xsl/letter.xsl <<'XML'
<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
    xpath-default-namespace="http://www.tei-c.org/ns/1.0"
    exclude-result-prefixes="#all">
  <xsl:output method="html" html-version="5" indent="yes"/>
  <xsl:param name="edition" select="'Brandt–Holub letters'"/>

  <xsl:template match="/TEI">
    <xsl:variable name="sent" select="teiHeader//correspAction[@type = 'sent']"/>
    <html>
      <head><title><xsl:value-of select="teiHeader//titleStmt/title"/></title></head>
      <body>
        <h1><xsl:value-of select="teiHeader//titleStmt/title"/></h1>
        <p class="meta"><xsl:value-of select="string-join(($sent/placeName, $sent/date/@when), ', ')"/></p>
        <xsl:apply-templates select="text/body"/>
        <footer><xsl:value-of select="$edition"/></footer>
      </body>
    </html>
  </xsl:template>

  <xsl:template match="p">
    <p><xsl:apply-templates/></p>
  </xsl:template>

  <xsl:template match="persName | placeName">
    <span class="{local-name()}"><xsl:apply-templates/></span>
  </xsl:template>

  <!-- Show the expansion, with the abbreviation as a tooltip -->
  <xsl:template match="choice[abbr and expan]">
    <abbr title="{abbr}"><xsl:value-of select="expan"/></abbr>
  </xsl:template>
</xsl:stylesheet>
XML
```

Each `xsl:template` is a rule, and `match` says which elements it is
for. `xsl:apply-templates` means "now handle what is inside", so the
rules call each other down the document. Text that no rule handles is
copied as it is.

`xpath-default-namespace` does for the stylesheet what
`declare default element namespace` does for a query: `p` means TEI's
`p` (see [the namespace trap](tei-corpus.md#3-the-namespace-trap)).
`exclude-result-prefixes="#all"` keeps namespace declarations out of the
HTML. `xsl:param` is a value you can set from outside, here the name of
the edition in the footer.

## 2. Run it

Stylesheets are stored like any other document. Keep them in their own
collection:

```sh
urdr shell --ca urdr-data/tls/server.crt -c '\create-collection edition xsl'
urdr shell --ca urdr-data/tls/server.crt -c '\store edition xsl/letter.xsl xsl/letter.xsl'
```

`\transform DB STYLESHEET SOURCE` runs it over a letter and prints the
result:

```
urdr> \transform edition xsl/letter.xsl letters/l001.xml
<!DOCTYPE html>
<html>
  <head>
    <meta http-equiv="Content-Type" content="text/html; charset=UTF-8">
    <title>Letter from Anna Brandt to Josef Holub</title>
  </head>
  <body>
    <h1>Letter from Anna Brandt to Josef Holub</h1>
    <p class="meta">Brno, 1820-03-14</p>
    <p>Dear friend, the river has frozen again and the mill stands still.
        I send you the seeds of the <abbr title="bot.">botanical</abbr> garden as promised.</p>
    <p>Write soon about the harvest in <span class="placeName">Olomouc</span>.</p>
    <footer>Brandt–Holub letters</footer>
  </body>
</html>
```

The `choice` became `<abbr title="bot.">botanical</abbr>`: the reader
sees the full word, and the abbreviation shows when the mouse rests on
it.

To set a parameter, add `NAME=VALUE` at the end. The value is one word,
since the shell splits the line at spaces:

```
urdr> \transform edition xsl/letter.xsl letters/l001.xml edition=Draft
```

The footer then reads `<footer>Draft</footer>`.

## 3. Serve a page over HTTP

A web site can ask the server for the page directly. The answer is the
HTML itself, with the type `text/html`, so a browser shows it as a page:

```sh
curl --cacert urdr-data/tls/server.crt -u "admin:$URDR_PASSWORD" \
  -H 'Content-Type: application/json' \
  -d '{"stylesheet": {"database": "edition", "path": "xsl/letter.xsl"},
       "source": {"database": "edition", "path": "letters/l002.xml"},
       "parameters": {"edition": "Draft"}}' \
  https://localhost:7878/v1/transform
```

```html
<!DOCTYPE html>
<html>
  <head>
    <meta http-equiv="Content-Type" content="text/html; charset=UTF-8">
    <title>Letter from Josef Holub to Anna Brandt</title>
  </head>
  <body>
    <h1>Letter from Josef Holub to Anna Brandt</h1>
    <p class="meta">Olomouc, 1820-04-02</p>
    <p>The seeds arrived safely. The harvest was poor, the river flooded the lower fields.</p>
    <p>My regards to <span class="persName">Mr Novak</span> at the mill.</p>
    <footer>Draft</footer>
  </body>
</html>
```

## 4. Build a whole site

A stylesheet can write several files with `xsl:result-document`. This
one reads every letter with `collection()`, writes a page for each with
the rules of `letter.xsl`, and adds a contents page:

```sh
cat > xsl/site.xsl <<'XML'
<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
    xpath-default-namespace="http://www.tei-c.org/ns/1.0"
    exclude-result-prefixes="#all">
  <xsl:import href="letter.xsl"/>
  <xsl:output method="html" html-version="5" indent="yes"/>

  <xsl:template name="xsl:initial-template">
    <xsl:variable name="letters" select="collection('/edition/letters')/TEI"/>
    <!-- One page per letter: l001.xml becomes l001.html -->
    <xsl:for-each select="$letters">
      <xsl:result-document href="{replace(base-uri(), '.*/(.*)\.xml$', '$1')}.html">
        <xsl:apply-templates select="."/>
      </xsl:result-document>
    </xsl:for-each>
    <!-- A contents page that links to them, oldest first -->
    <xsl:result-document href="index.html">
      <html>
        <head><title><xsl:value-of select="$edition"/></title></head>
        <body>
          <h1><xsl:value-of select="$edition"/></h1>
          <ul>
            <xsl:for-each select="$letters">
              <xsl:sort select="teiHeader//correspAction[@type = 'sent']/date/@when"/>
              <li><a href="{replace(base-uri(), '.*/(.*)\.xml$', '$1')}.html"><xsl:value-of select="teiHeader//titleStmt/title"/></a></li>
            </xsl:for-each>
          </ul>
        </body>
      </html>
    </xsl:result-document>
  </xsl:template>
</xsl:stylesheet>
XML
urdr shell --ca urdr-data/tls/server.crt -c '\store edition xsl/site.xsl xsl/site.xsl'
```

`xsl:import href="letter.xsl"` finds the first stylesheet next to this
one in the database, at `/edition/xsl/letter.xsl`. The stylesheet has no
source document: it starts at the template named
`xsl:initial-template`, so `\transform` is run without a SOURCE.

Urdr does not store the files a stylesheet writes. It hands them back,
and `\transform-save FOLDER ...` saves them in a folder on your
computer:

```
urdr> \transform-save site edition xsl/site.xsl
saved site/l001.html (588 bytes, html)
saved site/l002.html (510 bytes, html)
saved site/l003.html (426 bytes, html)
saved site/index.html (471 bytes, html)
```

`site/index.html` is the contents page:

```html
<!DOCTYPE html>
<html>
  <head>
    <meta http-equiv="Content-Type" content="text/html; charset=UTF-8">
    <title>Brandt–Holub letters</title>
  </head>
  <body>
    <h1>Brandt–Holub letters</h1>
    <ul>
      <li><a href="l001.html">Letter from Anna Brandt to Josef Holub</a></li>
      <li><a href="l002.html">Letter from Josef Holub to Anna Brandt</a></li>
      <li><a href="l003.html">Letter from Anna Brandt to Josef Holub</a></li>
    </ul>
  </body>
</html>
```

Open it in a browser and click through the letters. Run the command
again after every change to the letters, and the site follows.

## 5. Use a stylesheet inside a query

`fn:transform` runs a stylesheet from a query, so a query can pick what
to show and the stylesheet decides how it looks. Here a
[full-text search](full-text-search.md) finds the paragraphs about the
garden, and `letter.xsl` renders each one:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> for $hit in ft:search(collection('edition/letters')//p, 'garden')
   ..> return fn:transform(map {
   ..>   'stylesheet-location': '/edition/xsl/letter.xsl',
   ..>   'source-node': $hit
   ..> })?output;
<p>The new mill wheel turns at last, and the garden is green with your seedlings.</p>
<p>Dear friend, the river has frozen again and the mill stands still.
        I send you the seeds of the <abbr title="bot.">botanical</abbr> garden as promised.</p>
```

The source is a single `p`, so only the `p` rule and the rules below it
are used. The answer is a map, and `?output` takes the main result.

## Things to know

- Urdr runs XSLT 3.0. Stylesheets written for XSLT 1.0 or 2.0, such as
  the TEI Consortium's own, run unchanged.
- A stylesheet reads only from the database: `xsl:import`, `doc()` and
  `collection()` resolve there, and files on disk or on the web are
  never read.
- `xsl:value-of` with a `separator` that has spaces in it, such as
  `separator=", "`, loses the spaces at the moment. The stylesheet above
  uses `string-join` instead.
- A mistake in a stylesheet answers with XSLT's own error code and the
  place, for example `err:XTSE0010` for an element XSLT does not know.

[Running XSLT stylesheets](../xslt.md) is the reference, with the
TypeScript and Rust calls and every `fn:transform` option.

## Next

- [Correct a letter](updates.md) in place with XQuery Update.
- [Keep your stylesheets in a Studio project](studio-projects.md) while
  you work on them.
