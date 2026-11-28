# Transforming with XSLT from Rust

**XSLT** is a language for turning XML into something else: a web page,
plain text, or XML of another shape. A **stylesheet** is a set of rules
("when you meet a `book`, write an `<h1>` with its title"), and the
processor applies them to a **source** document. Urdr runs stylesheets
on the server, next to the data, and sends back what they write.

This page assumes a connection `db` as made in
[Connecting](connecting.md). [Running XSLT stylesheets](../xslt.md)
covers XSLT in Urdr in general, and the tutorial
[Turn the letters into web pages](../tutorials/xslt.md) walks through a
larger example.

## A stylesheet to work with

Store this as `xsl/book.xsl` in the `library` database. It renders one
book of the catalog, chosen by the parameter `id`:

```xml
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
                xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs">
  <xsl:output method="html" html-version="5"/>
  <xsl:param name="id" as="xs:string" required="yes"/>
  <xsl:param name="currency" as="xs:string" select="'EUR'"/>

  <xsl:template match="/">
    <xsl:variable name="book" select="//book[@id = $id]"/>
    <xsl:if test="empty($book)">
      <xsl:message terminate="yes">no book <xsl:value-of select="$id"/></xsl:message>
    </xsl:if>
    <html>
      <head><title><xsl:value-of select="$book/title"/></title></head>
      <body>
        <h1><xsl:value-of select="$book/title"/></h1>
        <p class="author"><xsl:value-of select="$book/author"/>, <xsl:value-of select="$book/@year"/></p>
        <p class="price"><xsl:value-of select="$book/price, $currency"/></p>
        <p><xsl:value-of select="$book/blurb"/></p>
      </body>
    </html>
  </xsl:template>
</xsl:stylesheet>
```

```rust
use urdr_client::v1::StoreMode;

db.create_collection("library", "xsl").await?;
db.store_document("library", "xsl/book.xsl", StoreMode::Upsert, &std::fs::read("book.xsl")?)
    .await?;
```

A stylesheet is stored like any XML document.

## Running it

```rust
use urdr_client::Transform;
use urdr_client::v1::value_item::Kind;

let results = db
    .transform(
        &Transform::stored("library", "xsl/book.xsl")
            .source("library", "books/catalog.xml")
            .param("id", vec![Kind::String("b1".into())]),
    )
    .await?;

let page = &results[0];
page.media_type; // "text/html"
page.text();     // "<!DOCTYPE html>\n<html>\n  <head>..."
```

`Transform::stored(database, path)` names the stylesheet, and the
builder methods say what to run it on and how. `transform` returns a
**`Vec` of results**: the main result first, then one for each extra
file the stylesheet writes (see below). Each `TransformResult` has:

| Field or method | What it is |
| --- | --- |
| `href` | `""` for the main result, or the `href` of the `xsl:result-document` that made it, as written. |
| `method` | The output method: `"html"`, `"xml"`, `"text"`, `"json"`... |
| `media_type` | Such as `"text/html"`: send it as the `Content-Type` of an HTTP response. |
| `encoding` | The character encoding of `data`, normally `"UTF-8"`. |
| `data` | The bytes, a `Vec<u8>`. |
| `text()` | The bytes as a `String`. |

The output method comes from the stylesheet's own `xsl:output`. Nothing
is stored: the results come back to you only.

## Every transform option

| Method | What it does |
| --- | --- |
| `Transform::stored(database, path)` | Runs the stylesheet stored there. |
| `Transform::sent(database, path, text)` | Runs the stylesheet `text`, sent with the request, as if it were stored at that path (see below). |
| `.source(database, path)` | The stored source document. |
| `.source_text(bytes)` | A source document sent with the request instead. Without any source, the stylesheet must start at a named template. |
| `.param(name, items)` | A value for one of the stylesheet's top-level `xsl:param`s, given as for [query variables](queries.md#how-rust-values-arrive). A required parameter that is missing fails with `err:XTDE0050`. |
| `.initial_template(name)` | Start by calling this named template, such as `"main"` (or `"Q{uri}main"`). Without it and without a source, a template named `xsl:initial-template` is called. |
| `.initial_mode(name)` | Apply templates to the source in this mode. Not together with `initial_template`. |
| `.timeout_ms(ms)` | Time limit on the server; past it, `urdr:TIME0001`. |
| `.cores(n)` | The most threads the transformation runs long loops on; 0, the default, is the server's number, which this can lower but not raise. The result is the same for every number. |
| `.assertions(true)` | Check `xsl:assert` instructions, which XSLT leaves off by default. A failing one stops the run with `err:XTMM9001`. |

## A page per book: several results

A stylesheet can write several files with `xsl:result-document`. Urdr
sends each one back as its own result, so you can build a whole static
site in one request. With this stylesheet stored as `xsl/site.xsl`:

```xml
<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="html" html-version="5"/>
  <xsl:template match="/catalog">
    <xsl:message>writing <xsl:value-of select="count(book)"/> pages</xsl:message>
    <xsl:for-each select="book">
      <xsl:result-document href="books/{@id}.html">
        <html><body><h1><xsl:value-of select="title"/></h1></body></html>
      </xsl:result-document>
    </xsl:for-each>
    <html><body><ul>
      <xsl:for-each select="book">
        <li><a href="books/{@id}.html"><xsl:value-of select="title"/></a></li>
      </xsl:for-each>
    </ul></body></html>
  </xsl:template>
</xsl:stylesheet>
```

```rust
use std::path::Path;

let mut messages = Vec::new();
let results = db
    .transform_with_messages(
        &Transform::stored("library", "xsl/site.xsl").source("library", "books/catalog.xml"),
        &mut messages,
    )
    .await?;
println!("stylesheet says: {messages:?}"); // ["writing 3 pages"]

for r in &results {
    let name = if r.href.is_empty() { "index.html" } else { r.href.as_str() };
    let file = Path::new("site").join(name); // site/index.html, site/books/b1.html, ...
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(&file, &r.data)?;
}
```

`transform_with_messages` works like `transform` and also collects the
text of each `xsl:message` (and of each failed `xsl:assert`), in order.

`href` is exactly what the stylesheet wrote. If the stylesheet is not
your own, check it before using it as a file path, so `../` cannot
write outside your folder.

## Trying a draft without storing it

While writing a stylesheet, send its text instead of storing each
draft. Give the path it *would* have as well: its `xsl:import`,
`xsl:include` and relative `doc()` calls then find their neighbours
there.

```rust
let draft = std::fs::read("book.xsl")?;
let results = db
    .transform(
        &Transform::sent("library", "xsl/book.xsl", &draft)
            .source("library", "books/catalog.xml")
            .param("id", vec![Kind::String("b2".into())]),
    )
    .await?;
```

The source can be sent the same way, for example the unsaved text of a
document: `.source_text(b"<catalog>...</catalog>")`.

A sent stylesheet may also be given an empty database and path
(`Transform::sent("", "", &draft)`). It can still read stored documents
by their full name, `doc('/library/books/catalog.xml')`, but it has no
folder of its own, so relative names such as `doc('catalog.xml')` and
its imports find nothing. The whole request travels as one message, so
a sent stylesheet and source together must stay under 16 MiB.

## Reading other documents from a stylesheet

A stylesheet's address in the database is `urdr:/database/path`, and
names inside it work like links between web pages: from
`/library/xsl/book.xsl`, `doc('../lookup/labels.xml')` reads
`/library/lookup/labels.xml`, and `doc('/other/x.xml')` reads a document
of the database `other`. Files on disk and web addresses are never read.
The user you are logged in as needs `read` on the stylesheet, its
imports, the source and every document it reads.

## When it fails

`transform` returns `ClientError::Server` carrying XSLT's own error code
and the message:

| Code | Meaning |
| --- | --- |
| `err:XTSE...` | The stylesheet itself is wrong, for example `err:XTSE0010` for an element XSLT does not know. The message gives line and column. |
| `err:XTDE0050` | A required parameter was not passed. |
| `err:XTMM9000` | An `xsl:message terminate="yes"` stopped the run. With `transform_with_messages`, its text is in your list even though the call failed, so you can show why. |
| `err:XTMM9001` | An `xsl:assert` failed (only with `.assertions(true)`). |
| `urdr:RES0001` | The stylesheet or source is not stored there. |

```rust
let mut messages = Vec::new();
let run = Transform::stored("library", "xsl/book.xsl")
    .source("library", "books/catalog.xml")
    .param("id", vec![Kind::String("zz".into())]);
match db.transform_with_messages(&run, &mut messages).await {
    Ok(results) => { /* ... */ }
    Err(e) if e.code() == Some("err:XTMM9000") => {
        println!("stopped: {}", messages.last().map_or("", String::as_str)); // "no book zz"
    }
    Err(e) => return Err(e),
}
```

## Transforming inside a query

A query can run a stylesheet too, with the standard `fn:transform`.
This is useful when the query picks what to render, or combines the
result with other data:

```rust
let r = db
    .query(
        &Query::new(
            r#"declare variable $id external;
               transform(map {
                 "stylesheet-location": "/library/xsl/book.xsl",
                 "source-node": doc("library/books/catalog.xml"),
                 "stylesheet-params": map { QName("", "id"): $id },
                 "delivery-format": "serialized"
               })?output"#,
        )
        .variable("id", vec![Kind::String("b3".into())]),
    )
    .await?;
let html = r.items[0].text();
```

`db.transform` is simpler when you just want the stylesheet's files;
`fn:transform` when the stylesheet is one step of a larger query. See
[decision `fn-transform`](../../decisions/fn-transform.md) for what it
supports.

## Speed

Compiling a stylesheet costs far more than running it, so the server
keeps each compiled stylesheet and reuses it while the stylesheet and
every module it imports are unchanged (decision `stylesheet-cache`).
The first run after a change is the slow one. Stored and sent
stylesheets are both kept, by their text and path. For a busy service,
also cache rendered pages in your program when the data changes
rarely, or render a whole site at once with `xsl:result-document` as
above.
