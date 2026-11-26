# Checking documents against a schema

A **schema** is a rulebook for a kind of document: which elements may
appear, in what order, and what their values look like (a date, a whole
number). **Validating** a document means checking it against that
rulebook. It catches mistakes a well-formedness check cannot, like a
`<letter>` without its `date`, or `n="twelve"` where a number belongs.

Urdr knows four schema languages:

- **XML Schema (XSD 1.1)**, the W3C's own.
- **RELAX NG**, a shorter rulebook language that TEI and many editions
  use, in its XML syntax (`.rng`) or its compact syntax (`.rnc`).
- **Schematron**, which does not describe the whole document but adds
  rules a grammar cannot say, such as "every book needs a price" or "a
  date must not be in the future". TEI's `tei_all.rng` carries such rules
  inside the RELAX NG grammar.
- **DTDs**, the oldest kind, declared in a document's `<!DOCTYPE>`.

The `\validate` command, the HTTP API, the clients and Studio's check as
you type use all four; queries have functions for them too (below).
Nothing is stored when you check: you can check a draft before you save
it.

## Which schema is used

You can name the schema yourself. Otherwise Urdr uses every schema the
document points to, the way an XML editor would:

- an `xml-model` processing instruction before the document element. Its
  `schematypens` says the language (XSD, RELAX NG or Schematron); without
  it, `type="application/xml-dtd"` means a DTD, and otherwise the file
  name's ending does (`.xsd`, `.rng`, `.rnc`, `.sch`, `.dtd`). When the
  file itself turns out to be in another language, as when a document
  names an `.xsd` with RELAX NG's `schematypens`, the file wins. A
  Schematron `phase` pseudo-attribute runs that phase;
- an `xsi:noNamespaceSchemaLocation` or `xsi:schemaLocation` attribute
  (XSD);
- a `<!DOCTYPE ... SYSTEM "letters.dtd">`, or a DOCTYPE whose internal
  subset declares elements. A DOCTYPE that only declares entities, as
  many TEI files have, is not a schema.

Each is checked in its own language, and the report lists the problems
of all of them. A RELAX NG grammar's embedded Schematron rules run with
it. TEI documents name `tei_all.rng` twice, once as RELAX NG and once as
Schematron; the rules then run once.

A schema you name yourself is read by its file name's ending, or, when
the name has none of the endings above, by its document element. A DTD
or a compact-syntax schema is not an XML document, so you store it as a
binary resource (`\store-binary`, or Studio's upload).

Paths work like links between web pages. In `/archive/letters/1752.xml`,
`../schemas/letters.xsd` means `/archive/schemas/letters.xsd`, and
`/other/schemas/x.xsd` names a schema in another database.

A schema on the web, such as TEI's
`https://tei-c.org/release/xml/tei/custom/schema/relaxng/tei_all.rng`,
is downloaded by the server the first time anyone checks against it, if
the administrator lists its site ([Schemas on the web](#schemas-on-the-web)).
This works for every language, and for what a schema pulls in: XSD
includes and imports, RELAX NG includes, Schematron includes, and the
files a DTD names.

Checking needs `read` on the document's collection and on each schema.

**Errors and advice.** Schematron checks can be marked as advice with
`role="warning"` (or `warn`, `nonfatal`) or `role="info"` (or
`information`). Those are listed as warnings and information, and do not
make the document invalid. Everything else is an error.

**What is left out.** When one of the schemas a document names is not
stored, the others are still checked, and the report's note says which
was left out. When none could be checked, the answer is "not checked",
with the note saying why. A Schematron rule that fails while it runs
(say it compares a word with a number) stops that schema's check and the
note says so; the other schemas still stand.

The server compiles each XML Schema and RELAX NG grammar it checks
against once and keeps it, so checking another document against TEI's
`tei_all.rng` does not read and compile it again. Before using a kept
schema, it checks that its files are still the versions it was compiled
from and that you may read them: an edited schema takes effect at the
next check. Schematron schemas and DTDs are read on every check.

## Schemas on the web

The server, not your editor, downloads web schemas, and only from sites
the administrator lists:

```toml
[schemas]
hosts = ["tei-c.org", "www.tei-c.org"]   # --allow-schema-host
max_file_size = "32MiB"                  # --max-schema-size
```

The list is empty at first, so nothing is downloaded until a site is on
it. Administrators can also add and remove sites while the server runs,
in Studio under **Settings › Schema sites**, in the shell with
`\add-schema-site` and `\remove-schema-site`, or from the clients
(`add_schema_site`, `addSchemaSite`); the server keeps those, and the
sites of `urdr.toml` stay fixed. A schema is downloaded once, over `https:` (or plain `http:`, below),
and kept by the server; every later check, by any user and from any client, uses that
copy, so results do not change when the site does and checks still work
when it is down. An administrator downloads a newer copy on purpose.
Includes and imports inside a web schema are downloaded the same way,
and each must also be on a listed site; so must every redirect.

An XML Schema may be spread over many files that include or import each
other, as TEI's `tei_all.xsd` is. Urdr reads each file once per check,
even when two files name each other. To stop a broken or hostile schema
from making the server read files forever, one XML Schema may be made of
at most **1,024 files**, with includes and imports nested at most **64
deep**. Both limits are fixed, not settings; a schema over them fails
with an error that says which limit it hit.

**Plain http.** Many documents, TEI's above all, still name their
schema as `http://www.tei-c.org/...`. Plain `http:` is not protected:
anyone between the server and the site (a public network, a proxy) can
read the schema and change it, and a changed schema can let mistakes
through, report errors that are not there, or run its Schematron rules
on your documents. So the server downloads a schema over plain `http:`
only when you agree. Studio asks once per project, explaining this, and
keeps your answer in the project (change it in the project's **Edit**
dialog); without a project, it asks once per visit. In the shell,
`\http-schemas on` or `urdr shell --allow-http-schemas` agrees, and the
clients have `set_allow_http_schemas` (Rust) and `allowHttp`
(TypeScript). Until you agree, the check says which schemas it did not
download. The site must still be listed. Once someone has downloaded a
schema over plain `http:`, the server's copy is used by everyone, like
any other copy; **Settings › Schema sites** marks it **plain http**, and an
administrator can refresh it. Where the site also has `https:`, changing
the document's address to `https://` avoids the question.

A download is refused (`urdr:PERM0001`) when the site is not listed, the
address is neither `https:` nor plain `http:` you agreed to, or the site's name leads to an address inside
the server's own network, such as `127.0.0.1`, `10.0.0.5` or
`169.254.169.254`, even when the site is listed. That keeps anyone from
using schema checks to reach the server's own network. A download that
is larger than `max_file_size` (32 MiB), takes longer than 30 seconds or
fails at the site is an error (`urdr:SCHM0001`) and keeps nothing. The
server keeps at most 1,000 downloaded schemas, 512 MiB together.

## From the shell

```text
urdr> \validate archive letters/1752.xml
invalid: 1 problem
  /letters[1]/letter[2]/@n: 'twelve' is not a valid xs:integer [cvc-datatype-valid.1.2.1]
checked: xsd
schemas: /archive/schemas/letters.xsd
urdr> \validate-file draft.xml archive letters/1753.xml
valid
checked: xsd
schemas: /archive/schemas/letters.xsd
urdr> \validate editions sermons/s1.xml
valid, 1 warning
  warning: /Q{http://www.tei-c.org/ns/1.0}TEI[1]/Q{http://www.tei-c.org/ns/1.0}text[1]: ...
checked: relax-ng, schematron
schemas: https://tei-c.org/release/xml/tei/custom/schema/relaxng/tei_all.rng
```

`\validate DB PATH [SCHEMA]` checks a stored document.
`\validate-file FILE DB PATH [SCHEMA]` checks a file on your computer as
if it were stored at PATH, so its schema hints resolve from there. Each
problem is shown with its place in the document. In
`/letters[1]/letter[2]/@n`, `[2]` means "the second `letter`", and the
constraint in square brackets names the XSD rule that was broken, or the
`id` of a Schematron check. Warnings and information are marked so.
`checked:` lists the languages the document was checked in, and `note:`
what was left out. One check lists every XSD problem in the document: an
element out of place does not hide mistakes in the elements next to it
or inside it.

## Over HTTP

```sh
curl -u admin -H 'Content-Type: application/json' https://localhost:7878/v1/validate \
  -d '{"database": "archive", "path": "letters/1752.xml"}'
```

Add `"text"` to check a draft instead of the stored document, and
`"schema"` to name the schema. The answer is a JSON report:
`{"status": "invalid", "schemas": [...], "issues": [{"constraint": ...,
"path": ..., "message": ..., "language": "relax-ng", "severity":
"error"}], "note": "", "languages": ["relax-ng", "schematron"]}`, where
`status` is `valid`, `invalid` or `no-schema` (then `note` says why
nothing was checked), `language` is `xsd`, `relax-ng`, `schematron` or
`dtd`, and `severity` is `error`, `warning` or `info`.
See [`docs/http-api.md`](../http-api.md#validation).

## XML Schema in queries

A query can load an XML Schema with `import schema` and check a document
with the `validate { }` expression. Checking does more than say yes or
no: it gives back a typed copy of the document, in which every value
has the type the schema gives it. Numbers then add and compare as
numbers, and dates as dates, instead of as text. Here the schema
`schemas/catalog.xsd` of the `library` database has the target
namespace `urn:example:catalog` and says that `year` is an `xs:gYear`
and `price` an `xs:decimal`:

```xquery
import schema namespace c = "urn:example:catalog"
  at "/library/schemas/catalog.xsd";

let $checked := validate { doc('library/books/catalog.xml') }
return sum($checked//c:price)
```

An invalid document stops the query with `err:XQDY0027`. Once imported,
the schema's types work everywhere a built-in type does:
`$x instance of element(*, c:book)`, `c:isbn('978-...')`,
`schema-element(c:book)`.

**Where the schema comes from.** The `at` part names it, as one or more
locations:

- `/database/collection/name.xsd`, a schema stored in any database;
- a relative path such as `../schemas/catalog.xsd`, which is read from
  next to the query's context document (`\context` in the shell, the
  `context` field over HTTP); without a context document, write the
  whole path;
- an `https://` address on a [listed schema site](#schemas-on-the-web),
  downloaded once and kept, like the schemas validation downloads.

Includes and imports inside the schema are found the same way. The
server does not look schemas up by namespace alone, so an `import
schema` without `at` fails with `err:XQST0059`.

**Who may use it.** You need `read` on the collection that holds the
schema and every file it includes, as for any document. A query never
agrees to plain `http:` by itself: a schema there is used only once the
server keeps a copy, that is after someone checked a document against it
and agreed (above). Until then the query fails with `err:XQST0059`,
saying so.

**Speed.** The server compiles each schema once and keeps it, for every
user, so only the first query that imports a large schema waits for it.
Before a kept schema is used, the server checks that each of its files
is still the version it was compiled from, and that you may read it, so
a schema you edit takes effect at the next query, and a schema you may
not read stays closed to you. Checking a document against a schema
keeps compiled XML Schemas and RELAX NG grammars the same way
([Which schema is used](#which-schema-is-used)).

Errors: `err:XQST0059` when no schema is found at the location, you may
not read it, it has another target namespace, or the download was
refused; `err:XQST0012` when it is not a valid schema.

## Checking a document again when an update changes it

An update query can change a document so that it no longer fits its
schema: a price that is no longer a number, a required element deleted.
`declare revalidation` tells the query to check every document it
changes once more, against the schemas it imports, before anything is
saved. Think of it as a proofreader who rereads the page after each
correction. It is part of the XQuery Update standard and works in every
tool that runs queries: the shell, the HTTP API, the clients and Studio.

```xquery
declare revalidation strict;
import schema namespace c = "urn:example:catalog"
  at "/library/schemas/catalog.xsd";

replace value of node doc('library/books/catalog.xml')//c:book[1]/c:price
  with 'eleven'
```

Here the schema says `price` is an `xs:decimal`, so the query fails with
`err:XQDY0027` and the catalog stays as it was. The three modes:

| Mode | What it does |
| --- | --- |
| `skip` (the default, also when the query says nothing) | No check: the changed document is saved as it is. |
| `lax` | Checks the elements the imported schemas declare and lets the rest pass. |
| `strict` | Checks every element; an element no schema declares fails with `err:XQDY0084`. |

If any changed document fails, the whole query changes nothing. A
stored document is saved as text, without the types the check gives it,
so for stored documents the mode is a validity check on save. For
documents a query builds or copies in memory (`copy ... modify`), the
new copy keeps the types the check gives it. The query needs `import
schema` for the schemas to check against. Details: decision
`update-revalidation` ([`docs/decisions/update-revalidation.md`](../decisions/update-revalidation.md)).

## RELAX NG and Schematron in queries

These two run inside a query, so you can check one document or a whole
collection, and use the answer like any other value. You hand the
functions the document and the schema, here both stored in the
`library` database of [Your first database](first-database.md), with a
RELAX NG schema at `schemas/catalog.rng` that wants `year` to be a year
and a Schematron schema at `schemas/catalog.sch` that wants every book
to have a price:

```xquery
validate:rng(doc('library/books/catalog.xml'), doc('library/schemas/catalog.rng'))
```

The answer is `true` or `false`. To see why, ask for the report:

```xquery
validate:rng-report(doc('library/books/catalog.xml'), doc('library/schemas/catalog.rng'))
```

```xml
<validate:report xmlns:validate="urn:urdr:validate" valid="false">
  <validate:error path="/catalog/book[2]/@year">the value 'MDCCCXIII' of attribute 'year' is not valid</validate:error>
</validate:report>
```

`validate:schematron` and `validate:schematron-report` work the same
way. The report is SVRL, Schematron's standard report format, which
lists each rule that fired and each assertion that failed, with its
message:

```xquery
validate:schematron-report(doc('library/books/catalog.xml'), doc('library/schemas/catalog.sch'))
```

```xml
<svrl:schematron-output xmlns:svrl="http://purl.oclc.org/dsdl/svrl" phase="#ALL">
  <svrl:active-pattern/>
  <svrl:fired-rule context="book"/>
  <svrl:fired-rule context="book"/>
  <svrl:failed-assert test="price" location="/Q{}catalog[1]/Q{}book[2]">
    <svrl:text>Every book needs a price.</svrl:text>
  </svrl:failed-assert>
</svrl:schematron-output>
```

To find every document in a collection that breaks the rules:

```xquery
for $d in collection('library/books')
where not(validate:rng($d, doc('library/schemas/catalog.rng')))
return document-uri($d)
```

A few things to know:

- The prefix `validate` needs no declaration.
- A RELAX NG schema in **compact syntax** (`.rnc`) is a string: pass
  the text itself, in the query or as an external variable, with
  `map { 'syntax': 'compact' }` as a third argument. A query on the
  server cannot read a stored file with `unparsed-text` (it answers
  `err:FOUT1170`), so store the schema in the XML syntax if it should
  live in the database.
- A RELAX NG grammar with **embedded Schematron rules**, as TEI's
  `tei_all.rng` has, can be passed to `validate:schematron` to run those
  rules.
- `validate:schematron` answers `false` only for real errors: a message
  marked `role="warning"`, `"info"` or `"nonfatal"` shows in the report
  but does not make the document invalid. A third argument
  `map { 'phase': 'ID' }` runs one phase of the schema.
- `include` and `import` inside these schemas are not followed yet, and
  the schema has to be passed as a node: these functions do not download
  schemas from the web.
- A broken schema answers `urdr:VALS0001`, with the reason and place; a
  Schematron schema that cannot run (an unknown phase, an error in a
  rule's XPath) answers `urdr:VALS0002`.

The full list of signatures is in
[`docs/query/validation.md`](../query/validation.md).

## What a schema allows

Sometimes you want the rulebook itself rather than a verdict: which
elements may go inside a `book`, which attributes it needs. The
`\describe-schema` command lists that, one block per element, for an
XML Schema or a RELAX NG schema in XML syntax:

```text
urdr> \describe-schema library books/catalog.xml /library/schemas/catalog.rng
schemas: /library/schemas/catalog.rng
author
  text
book
  children: author, price, title
  attributes: id (required), year (required)
catalog (root)
  children: book
price
  text
title
  text
```

`(root)` marks an element that may be the document element. Listed
values show as `= a | b`, and `*` means a wildcard lets in more than is
listed. The schema is found as for `\validate`: the one you name, or the
one the document points to. `\describe-schema-file FILE DB PATH
[SCHEMA]` does the same for a file on your computer. Studio uses the same
outline to suggest elements and attributes as you type
([Using Studio](studio.md)). The clients have `describe_schema` (Rust)
and `describeSchema` (TypeScript). RELAX NG compact syntax and DTDs are
not described yet: the answer says no schema was found, and why.

## From the clients and Studio

The TypeScript client's `validate` and the Rust client's `validate` send
a text the same way; each issue has its `language` and `severity`, and
the report its `languages`. Studio's XML editor checks as you type and
lists problems under Problems, Schematron advice as warnings
([Using Studio](studio.md)). A server before protocol 1.7 checks XML
Schema only. Studio checks a project's own files in the browser with the
same validators, compiled to WebAssembly, so that works without a server
([Project files and their schemas](studio.md#project-files-and-their-schemas)).

## Not yet

- Listing and refreshing downloaded schemas and the sites from the HTTP
  API (Studio, the shell's `\schemas`, `\refresh-schemas` and
  `\forget-schemas`, the clients and the protocol have them:
  [Schema sites](studio.md#schema-sites)).
- Suggestions from DTDs and RELAX NG compact syntax in `\describe-schema`
  and Studio.
- Finding a schema for `import schema` by its namespace alone.
- Checking documents automatically when they are stored.
