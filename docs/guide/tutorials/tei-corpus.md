# Tutorial: load a TEI corpus and find your way around it

**TEI** is the XML vocabulary most digital editions use for letters,
manuscripts and dictionaries. This tutorial loads a small TEI corpus into
Urdr and asks it the questions you would ask on a first day with a new
edition: how many documents are there, who wrote to whom, and when. The
other tutorials build on the same data.

You need a running server and the shell, as in
[Getting started](../getting-started.md). The commands assume you are in
the folder that holds `urdr-data`, with your password set once:

```sh
export URDR_PASSWORD='a long passphrase'
```

## 1. Make the sample letters

The corpus is three invented letters between Anna Brandt and Josef Holub.
Each is a TEI document with a header and a body. The header holds the
title and, in `correspDesc`, the sender, receiver, place and date. Paste
this into a terminal to write the letters to a folder `letters`:

```sh
mkdir -p letters
cat > letters/l001.xml <<'XML'
<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader>
    <fileDesc>
      <titleStmt><title>Letter from Anna Brandt to Josef Holub</title></titleStmt>
      <publicationStmt><p>Sample data for the Urdr guide.</p></publicationStmt>
      <sourceDesc><p>Invented.</p></sourceDesc>
    </fileDesc>
    <profileDesc>
      <correspDesc>
        <correspAction type="sent"><persName ref="#brandt">Anna Brandt</persName><placeName>Brno</placeName><date when="1820-03-14"/></correspAction>
        <correspAction type="received"><persName ref="#holub">Josef Holub</persName></correspAction>
      </correspDesc>
    </profileDesc>
  </teiHeader>
  <text>
    <body>
      <p>Dear friend, the river has frozen again and the mill stands still.
        I send you the seeds of the <choice><abbr>bot.</abbr><expan>botanical</expan></choice> garden as promised.</p>
      <p>Write soon about the harvest in <placeName>Olomouc</placeName>.</p>
    </body>
  </text>
</TEI>
XML
cat > letters/l002.xml <<'XML'
<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader>
    <fileDesc>
      <titleStmt><title>Letter from Josef Holub to Anna Brandt</title></titleStmt>
      <publicationStmt><p>Sample data for the Urdr guide.</p></publicationStmt>
      <sourceDesc><p>Invented.</p></sourceDesc>
    </fileDesc>
    <profileDesc>
      <correspDesc>
        <correspAction type="sent"><persName ref="#holub">Josef Holub</persName><placeName>Olomouc</placeName><date when="1820-04-02"/></correspAction>
        <correspAction type="received"><persName ref="#brandt">Anna Brandt</persName></correspAction>
      </correspDesc>
    </profileDesc>
  </teiHeader>
  <text>
    <body>
      <p>The seeds arrived safely. The harvest was poor, the river flooded the lower fields.</p>
      <p>My regards to <persName>Mr Novak</persName> at the mill.</p>
    </body>
  </text>
</TEI>
XML
cat > letters/l003.xml <<'XML'
<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader>
    <fileDesc>
      <titleStmt><title>Letter from Anna Brandt to Josef Holub</title></titleStmt>
      <publicationStmt><p>Sample data for the Urdr guide.</p></publicationStmt>
      <sourceDesc><p>Invented.</p></sourceDesc>
    </fileDesc>
    <profileDesc>
      <correspDesc>
        <correspAction type="sent"><persName ref="#brandt">Anna Brandt</persName><placeName>Brno</placeName><date when="spring 1821"/></correspAction>
        <correspAction type="received"><persName ref="#holub">Josef Holub</persName></correspAction>
      </correspDesc>
    </profileDesc>
  </teiHeader>
  <text>
    <body>
      <p>The new mill wheel turns at last, and the garden is green with your seedlings.</p>
    </body>
  </text>
</TEI>
XML
```

Two of the letters have small faults on purpose. One gives its date as
`spring 1821`, and one mentions a person without saying who that is. The
[validation tutorial](validation.md) catches both.

## 2. Load them

Make a database for the edition, then import the folder into a
collection `letters`:

```sh
urdr shell --ca urdr-data/tls/server.crt -c '\create-database edition'
urdr import --ca urdr-data/tls/server.crt ./letters edition letters
```

The import answers `stored 3 documents, created 1 collection, skipped 0
files, 0 failed`.

`urdr import` stores every `.xml` file it finds, and a sub-folder becomes
a sub-collection of the same name. Sub-collections are handy for
organising a large edition by year or by archive. Keep one thing in mind,
though: a full-text index only speeds up searches of a collection that
has no sub-collections (see the [full-text tutorial](full-text-search.md)).
Importing the same folder again replaces the documents that changed, so
you can keep editing the files and re-import them.

## 3. The namespace trap

Open the shell (`urdr shell --ca urdr-data/tls/server.crt`) and count the
letters:

```
urdr> count(collection('edition/letters'));
3
urdr> count(collection('edition/letters')//TEI);
0
```

Three documents, but no `TEI` element? Every TEI element lives in the
**namespace** `http://www.tei-c.org/ns/1.0`. A namespace is a long name
that keeps TEI's `<title>` apart from every other vocabulary's
`<title>`, a bit like a country code on a phone number. A plain `TEI` in a
query means "TEI in no namespace", which these documents do not have.
There are three ways to say what you mean:

```
urdr> count(collection('edition/letters')//*:TEI);
3
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> count(collection('edition/letters')//TEI);
3
```

- `*:TEI` means "TEI in any namespace". It is quick for trying things
  out.
- `declare default element namespace` makes every element name without a
  prefix a TEI name. It is the usual choice for TEI work, and the rest of
  these tutorials use it.
- `declare namespace tei = '...'` lets you write `tei:TEI`, `tei:title`
  and so on. It is useful when a query mixes TEI with another
  vocabulary:

```
urdr> declare namespace tei = 'http://www.tei-c.org/ns/1.0';
   ..> collection('edition/letters')//tei:titleStmt/tei:title/string();
Letter from Anna Brandt to Josef Holub
Letter from Josef Holub to Anna Brandt
Letter from Anna Brandt to Josef Holub
```

## 4. Who wrote to whom, and when

Each letter's `correspAction type="sent"` holds the sender, the place and
the date. A `for` loop over the letters, sorted by date, gives a simple
calendar of the correspondence:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> for $l in collection('edition/letters')/TEI
   ..> let $sent := $l//correspAction[@type = 'sent']
   ..> order by $sent/date/@when
   ..> return $sent/date/@when || ' ' || $sent/persName || ' (' || $sent/placeName || ')';
1820-03-14 Anna Brandt (Brno)
1820-04-02 Josef Holub (Olomouc)
spring 1821 Anna Brandt (Brno)
```

`||` joins the text of each part into one string.

## 5. Read one letter

`\context` picks a document for paths to start from, so you can look
inside one letter without naming it every time. `normalize-space()`
turns the line breaks and indentation of the source into single spaces:

```
urdr> \context edition letters/l002.xml
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> //body/p ! normalize-space();
The seeds arrived safely. The harvest was poor, the river flooded the lower fields.
My regards to Mr Novak at the mill.
urdr> \context off
```

`!` applies what follows it to each item on its left, here each
paragraph.

## 6. List the people and places

An edition usually wants a list of every person and place mentioned in
the text. `distinct-values` removes the duplicates:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> for $name in distinct-values(collection('edition/letters')//body//(persName | placeName))
   ..> order by $name
   ..> return $name;
Mr Novak
Olomouc
```

## 7. Count letters per year

`group by` collects the letters that share a value, like a pivot table in
a spreadsheet:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> for $l in collection('edition/letters')/TEI
   ..> let $year := substring($l//correspAction[@type = 'sent']/date/@when, 1, 4)
   ..> group by $year
   ..> order by $year
   ..> return $year || ': ' || count($l) || ' letter(s)';
1820: 2 letter(s)
spri: 1 letter(s)
```

The year `spri` is the first four letters of `spring 1821`: the third
letter's date is not a date. A query that expects clean data gives odd
answers when the data is not clean, and that is what schema checks are
for. The [validation tutorial](validation.md) finds this fault for you.

## Next

- [Search the letters' text](full-text-search.md), ranked by relevance.
- [Check the corpus](validation.md) against RELAX NG and Schematron.
- [Turn the letters into HTML](xslt.md) with an XSLT stylesheet.
- [Correct a letter](updates.md) in place with XQuery Update.
- [Keep your working files in a Studio project](studio-projects.md).
