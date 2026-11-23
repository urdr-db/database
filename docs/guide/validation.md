# Checking documents against a schema

A **schema** is a rulebook for a kind of document: which elements may
appear, in what order, and what their values look like (a date, a whole
number). **Validating** a document means checking it against that
rulebook. It catches mistakes a well-formedness check cannot, like a
`<letter>` without its `date`, or `n="twelve"` where a number belongs.

Urdr knows three schema languages:

- **XML Schema (XSD 1.1)**, the W3C's own. The `\validate` command, the
  HTTP API, the clients and Studio check documents against it.
- **RELAX NG**, a shorter rulebook language that TEI and many editions
  use. Queries check against it with `validate:rng` (below).
- **Schematron**, which does not describe the whole document but adds
  rules a grammar cannot say, such as "every book needs a price" or "a
  date must not be in the future". Queries run it with
  `validate:schematron` (below).

DTDs are still being built. Nothing is stored when you check: you can
check a draft before you save it.

## Which schema is used

You can name the schema yourself. Otherwise Urdr uses the one the
document points to, the way an XML editor would: an
`xsi:noNamespaceSchemaLocation` or `xsi:schemaLocation` attribute, or an
`xml-model` processing instruction. Paths work like links between web
pages. In `/archive/letters/1752.xml`, `../schemas/letters.xsd` means
`/archive/schemas/letters.xsd`, and `/other/schemas/x.xsd` names a schema
in another database.

A schema on the web, such as TEI's
`https://tei-c.org/release/xml/tei/custom/schema/relaxng/tei_all.rng`,
is downloaded by the server the first time anyone checks against it, if
the administrator lists its site ([Schemas on the web](#schemas-on-the-web)).

Checking needs `read` on the document's collection and on each schema.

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
in Studio under **Admin › Schema sites**; the server keeps those, and the
sites of `urdr.toml` stay fixed. A schema is downloaded once, over `https:` only, and kept by the
server; every later check, by any user and from any client, uses that
copy, so results do not change when the site does and checks still work
when it is down. An administrator downloads a newer copy on purpose.
Includes and imports inside a web schema are downloaded the same way,
and each must also be on a listed site; so must every redirect.

A download is refused (`urdr:PERM0001`) when the site is not listed, the
address is not `https:`, or the site's name leads to an address inside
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
schemas: /archive/schemas/letters.xsd
urdr> \validate-file draft.xml archive letters/1753.xml
valid
schemas: /archive/schemas/letters.xsd
```

`\validate DB PATH [SCHEMA]` checks a stored document.
`\validate-file FILE DB PATH [SCHEMA]` checks a file on your computer as
if it were stored at PATH, so its schema hints resolve from there. Each
problem is shown with its place in the document. In
`/letters[1]/letter[2]/@n`, `[2]` means "the second `letter`", and the
constraint in square brackets names the XSD rule that was broken.

## Over HTTP

```sh
curl -u admin -H 'Content-Type: application/json' https://localhost:7878/v1/validate \
  -d '{"database": "archive", "path": "letters/1752.xml"}'
```

Add `"text"` to check a draft instead of the stored document, and
`"schema"` to name the schema. The answer is a JSON report:
`{"status": "invalid", "schemas": [...], "issues": [{"constraint": ...,
"path": ..., "message": ...}], "note": ""}`, where `status` is `valid`,
`invalid` or `no-schema` (then `note` says why nothing was checked).
See [`docs/http-api.md`](../http-api.md#validation).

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
  `unparsed-text(...)` or the text itself, with
  `map { 'syntax': 'compact' }` as a third argument.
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
a text the same way. Studio's XML editor checks as you type and lists
problems under Problems ([Using Studio](studio.md)).

## Not yet

- DTD validation.
- RELAX NG and Schematron from `\validate`, the HTTP API and Studio's
  check as you type (they work in queries, above).
- Listing and refreshing downloaded schemas and the sites from the shell
  and the HTTP API (Studio and the protocol have them:
  [Schema sites](studio.md#schema-sites)).
- The `validate { }` expression in queries with schemas on the web.
- Checking documents automatically when they are stored.
