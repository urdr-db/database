# Tutorial: keep an edition's working files in a Studio project

The other tutorials typed queries into the shell. Real work on an
edition collects files you come back to: the check you run after every
import, the stylesheet you are still improving, a few documents you are
correcting. A Studio **project** keeps those files together, in folders,
on your side. The database does not see a project. It only sees what you
choose to save into it.

This tutorial builds a project for the letters of the
[TEI corpus tutorial](tei-corpus.md). It uses the schemas of the
[validation tutorial](validation.md) and the stylesheet of the
[XSLT tutorial](xslt.md), so do those first.

You need Studio served by your server, as in
[Using Studio](../studio.md): start the server with `--studio DIR` and
open `https://localhost:7878/studio/`. Log in as `admin`.

## 1. Make the project

Click the box icon on the left rail to open **Projects**, then
**New project**. Name it `Brandt–Holub letters`, pick the **Letter**
icon and the **Plum** colour, and click **Create**.

Studio opens the new project in Query. Its name is at the top of the
panel on the left, and its icon and colour show in the title bar, so you
can always tell which project you are in.

## 2. Keep the corpus check as a file

In the project panel, click **New folder** and name it `queries`. With
the folder selected, click **New file**, name it `check` and choose
**XQuery** as its **Kind**. Studio adds the extension, so the file is
`queries/check.xq`, and opens it in a tab.

Paste in the report from the
[validation tutorial](validation.md#5-one-report-for-the-whole-corpus):

```xquery
declare namespace svrl = 'http://purl.oclc.org/dsdl/svrl';
let $rng := doc('edition/schemas/letters.rng')
let $sch := doc('edition/schemas/letters.sch')
for $d in collection('edition/letters')
let $name := substring-after(document-uri($d), 'letters/')
return (
  validate:rng-report($d, $rng)//validate:error ! ($name || '  RELAX NG    ' || .),
  validate:schematron-report($d, $sch)//svrl:failed-assert ! ($name || '  Schematron  ' || normalize-space(svrl:text))
)
```

In a file the final `;` of the shell is not needed. Press Ctrl+Enter
(⌘Enter on a Mac), or click **Run**. Results shows two items:

```
1  l002.xml  Schematron  Say who "Mr Novak" is: add a ref to the list of people.
2  l003.xml  RELAX NG    the value 'spring 1821' of attribute 'when' is not valid
```

What you type is kept in the project a moment later. Ctrl+S (⌘S) keeps
it at once, and the status line says `Kept in the project` with the
time. Close the tab, reload the page, or come back next week: the file
is still there, under `queries`.

## 3. Add the letters to the project

Open **Browse** (the database icon on the rail) and click `edition`.
Right-click the `letters` collection and choose
**Add to Brandt–Holub letters**. (To add a whole database, use
**Add databases** at the head of **In the database** in Query, or
**Add to project** at the top of the database in Browse.)

Back in Query, the collection is listed under **In the database** at the
bottom of the project panel, with the database name beside it. Click it
to open the collection in Browse. The entry only points at the
database: nothing is copied.

## 4. Work on the stylesheet in the project

In Browse, open the `xsl` collection, right-click `letter.xsl` and
choose **Copy into Brandt–Holub letters**. The copy opens in a tab and
appears in the project with a small database mark: it is **linked** to
`edition/xsl/letter.xsl`.

An XSLT tab runs as a stylesheet. Click **Source**, type `edition` as
the database and `letters/l001.xml` as the document path, click
**Apply**, then **Run**. Results shows the page, the same HTML that
`\transform` printed in the [XSLT tutorial](xslt.md#2-run-it), with a
preview.

Now change the edition's name. In the `xsl:param` line, replace
`'Brandt–Holub letters'` with
`'The letters of Anna Brandt and Josef Holub'`, and click
**Save to database** on the tab bar. Because the file is linked, it is
saved straight back to where it came from, and the status line says
`Saved to edition / xsl/letter.xsl`. From the shell, every
`\transform` now uses the new name:

```
urdr> \get edition xsl/letter.xsl
```

shows `<xsl:param name="edition" select="'The letters of Anna Brandt and Josef Holub'"/>`.

If someone else saved the stylesheet after you copied it, Studio does
not overwrite their work: it asks first, and you can replace it or keep
theirs.

A file you made in the project, such as `check.xq`, can be saved to the
database too. The first save asks for the database and the path, and
links the file. XQuery files are stored exactly as written, as binary
resources, so that a team shares the same query. Queries do not see
them as XML.

## 5. Keep a copy, or share it

Projects live in your browser, for this Studio address, and anyone using
the same browser profile sees them. Clearing the browser's site data
deletes them. There are two ways to keep them safe.

**As a zip.** On the Projects page, click the arrow on the project's
card to download it as a zip. For this project the zip holds:

```
.urdr-project.json
letter.xsl
queries/check.xq
```

`.urdr-project.json` keeps the name, icon, colour, the letters collection entry and the
link of `letter.xsl` to `edition/xsl/letter.xsl`. A colleague can open
it with **Import…** on their own Projects page and gets the same
project, its databases and links included.

**In a folder on disk** (Chrome and Edge only). Right-click the
project's card and choose **Keep in a folder on disk…**, then pick an
empty folder. From then on, the files are written there instead of in
the browser, so your editor, git and your backups see them too. That is
the usual way to keep an edition's queries and stylesheets under version
control next to its XML. **Open folder…** on the Projects page opens
such a folder again, in another browser or on another computer.

## What you have now

- `queries/check.xq`, the corpus check, one click from running.
- The letters collection, one click away under **In the database**.
- `letter.xsl`, linked to the stored stylesheet, so that improving it
  is edit, Run, Save to database.

[Using Studio](../studio.md#projects-your-own-files) describes every
part of projects, including the right-click menus and what happens when
a file on disk changes while it is open.
