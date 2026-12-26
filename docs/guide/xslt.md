# Running XSLT stylesheets

XSLT is a language for turning XML into something else: an HTML page, a
different XML layout, plain text. A **stylesheet** is the recipe, and the
**source document** is what it cooks. Urdr runs stylesheets inside the
server, next to the data, so rendering a dictionary entry as a web page
is one request instead of "fetch the entry, then transform it on your own
computer".

Stylesheets are stored in the database like any other XML document, or
sent with the request. Urdr runs XSLT 3.0, and 1.0 and 2.0 stylesheets
run unchanged (decision 69).

## Running a stored stylesheet

Store the stylesheet, then run it over a stored document. In the shell:

```text
urdr> \store dict xsl/entry.xsl entry.xsl
urdr> \transform dict xsl/entry.xsl entries/water.xml
<section id="water"><h1>water</h1> ...
```

`\transform DB STYLESHEET [SOURCE] [NAME=VALUE ...] [--OPTION ...]` prints the result.
Words with `=` set the stylesheet's parameters (its top-level
`xsl:param`s) to text: `\transform dict xsl/entry.xsl entries/water.xml
title=Headword`. Options after the words change the rest:

- `--source DB PATH` takes the source from another database;
- `--source-file FILE` sends a file from your computer as the source;
- `--stylesheet-file FILE` sends a stylesheet from your computer, read as
  if it were stored at STYLESHEET, so you can try changes before storing
  them: `\transform dict xsl/entry.xsl entries/water.xml
  --stylesheet-file entry.xsl`;
- `--template NAME` starts at a named template, and `--mode NAME` applies
  templates in that mode;
- `--bound` also sends the values set with `\bind`, with their types, so
  a parameter declared `as="xs:integer"` gets a number.

Over HTTP, send a JSON body to `POST /v1/transform`:

```sh
curl -u admin -H 'Content-Type: application/json' https://localhost:7878/v1/transform -d '{
  "stylesheet": {"database": "dict", "path": "xsl/entry.xsl"},
  "source": {"database": "dict", "path": "entries/water.xml"},
  "parameters": {"title": "Headword"}
}'
```

The answer is the result itself, with its media type (`text/html` for the
`html` output method), so a browser shows it as a page. From the
TypeScript client:

```ts
const [page] = await db.transform(
  { database: "dict", path: "xsl/entry.xsl" },
  { source: { database: "dict", path: "entries/water.xml" }, parameters: { title: "Headword" } },
);
page.text(); // "<section id=..."
```

The Rust client has `Client::transform` with `Transform::stored(...)`.

## Sending a stylesheet or source with the request

While you are writing a stylesheet you may not want to store each draft.
Send its text instead, with the path it *would* have: its `xsl:import`
and `xsl:include` still find their neighbours there. Over HTTP, add
`"text"` beside `database` and `path`; in TypeScript, `text` in the same
object; in Rust, `Transform::sent`. A source document can be sent the
same way, for example the unsaved text in an editor. A source sent
without a path has the stylesheet's address as its base, so a relative
reference it holds, as in `document(@href)`, resolves from the
stylesheet.

## Imports, includes and other documents

A stylesheet's address in the database is `urdr:/database/path`. Relative
references resolve from there, like links between web pages: in
`/dict/xsl/entry.xsl`, `<xsl:import href="common.xsl"/>` reads
`/dict/xsl/common.xsl`, and `doc('../lookup/labels.xml')` reads
`/dict/lookup/labels.xml`. `/otherdb/path` names a document in another
database. Files on disk and web addresses are never read.

`xsl:strip-space` and `xsl:preserve-space` hold for every document the
stylesheet reads, not only for the source: with
`<xsl:strip-space elements="*"/>`, a document read with `doc()`,
`document()` or `collection()` comes without its whitespace-only text
nodes too, so `position()` and `count(node())` give what they give in
other XSLT processors. The stored documents do not change. The server
builds a stripped copy of each document such a stylesheet reads, which
takes time and counts toward the memory limit of the request, so
declare stripping only where the stylesheet needs it. The copy is a
tree of its own: a node from it is never the same node as one your
stylesheet got another way, such as a parameter.

A stylesheet reads only what its user may read: running it needs `read`
on the stylesheet, its imported modules and the source document. A
document named in `doc()` that you may not read is simply not there
(`FODC0002`), as in queries.

A stylesheet runs with your privileges, so a stored stylesheet, a
module it imports or includes, and a package it uses run only if
everyone who may change them already holds every privilege you have,
the rule for [XQuery library modules](modules.md#who-may-load-a-module).
Keep shared stylesheets where only equally or more privileged users may
write.

A stylesheet can share functions with your queries: `fn:load-xquery-module`
loads an XQuery library module stored in a database, under the same two
rules (you may read it, and nobody with fewer privileges may change
it). Name the module by its place, as `/dict/modules/text.xqm`, or
relative to the stylesheet you run:

```xml
<xsl:variable name="text" select="load-xquery-module('urn:dict:text',
    map { 'location-hints': '../modules/text.xqm' })"/>
<xsl:value-of select="$text?functions(QName('urn:dict:text', 'title'))?1(form)"/>
```

## Several output files (`xsl:result-document`)

A stylesheet can write more than one result, for example one page per
entry, with `xsl:result-document href="..."`. Urdr does not store these:
it hands every result back, and you decide where they go (decision
`transform-request`).

- **Shell:** `\transform` prints the main result and lists the others;
  `\transform-save FOLDER DB STYLESHEET [SOURCE] [NAME=VALUE ...]` saves
  each one in FOLDER under its `href`. An `href` that would leave the
  folder, such as `../x` or `/etc/x`, is refused.
- **HTTP:** the main result comes back as usual, and the header
  `Urdr-Result-Documents` says how many others there are. Ask with
  `?results=all` to get them all in one JSON object:
  `{"results": [{"href": "", "method": "html", "media_type": "text/html",
  "encoding": "UTF-8", "data": "..."}, ...]}`. The main result is first,
  with an empty `href`.
- **Clients:** `transform` returns a list, main result first.

No two results may have the same `href` (`err:XTDE1490`). When an
`xsl:try` catches an error, what it had written to its own result is
undone, but a result document it had finished before the error stays,
and its `href` stays taken: writing it again, in the `xsl:catch` too, is
`err:XTDE1490`. The document that was being written when the error came
is dropped, and its `href` is free (decision `result-documents-in-try`).

Stylesheets written for XSLT 1.0 that write several files with EXSLT's
`exsl:document`, as the DocBook stylesheets do for chunked output, work
as they are: `exsl:document` is run as `xsl:result-document`, and each
file comes back as a result document (decision `exsl-document`).

An `xsl:try` with `rollback-output="no"` says that its output need not
be kept for undoing. Once an instruction inside it has written
something to the result, a later error it would have caught stops the
transformation with `err:XTDE3530` instead; the message names the
original error. An `xsl:try` around it can catch that. Inside a
variable or a function, and before anything is written, the error is
caught as usual (decision `try-without-rollback`). Leave the attribute
out, or say `yes`, to catch errors after output.

## Limits and errors

A transformation runs under the same limits as a query: the server's
memory and result-size limits, and a time limit you can set
(`\timeout` in the shell, `timeout_ms` over HTTP, `timeoutMs` in
TypeScript). It runs the turns of a long `xsl:for-each` or
`xsl:apply-templates` on several cores, as many as the server gives a
query; `cores` asks for fewer (`\cores` in the shell, `cores` over HTTP
and in the Rust and TypeScript clients), and the result is the same for
every number. A streamed transformation runs on one. Errors carry XSLT's own codes, with the place in the
stylesheet: `err:XTSE0010` for an element XSLT does not know,
`err:XTDE0050` for a required parameter that was not given. Over HTTP
they answer `400`; a missing stylesheet or source answers `404`
(`urdr:RES0001`).

## Compiled once, run many times

The server keeps the 64 stylesheets it compiled most recently, so the
second run of a stylesheet skips compiling it. Each run still reads the
stylesheet and everything it imports or includes, with your permissions,
and compiles again when any of those texts changed: storing a new
version of a stylesheet takes effect on its next run. This works the same
for stored stylesheets, sent ones and `fn:transform`.

A static expression (`use-when`, a static variable or parameter, a
shadow attribute) can call `fn:transform` on the server. The stylesheet
it names is read with your permissions, and the transformation counts
against the time and memory limits of your request. A stylesheet that
does this is compiled again on every run, because the server does not
track what that transformation read. If the transformation returns a
function (`"delivery-format": "raw"`), the static expressions after it
can call the function, and so can the templates when the stylesheet
runs.

A static variable can hold a function of its own too, for example
`<xsl:variable name="times" static="yes" select="function($n) { $n *
$factor }"/>`, and templates can call it. A stylesheet with such a
variable is compiled again on every run as well.

## Calling a stylesheet from a query (`fn:transform`)

A query can run a stylesheet with `fn:transform` and keep working with
the result, for example to render a search hit:

```xquery
let $hit := collection("/dict/entries")//entry[form = "water"]
return fn:transform(map {
  "stylesheet-location": "/dict/xsl/entry.xsl",
  "source-node": root($hit),
  "stylesheet-params": map { QName("", "title"): "Headword" },
  "delivery-format": "serialized"
})?output
```

The answer is a map: the main result under `"output"`, and each
`xsl:result-document` under its `href`. Give `"base-output-uri"` and the
keys become full addresses resolved from it, with the main result under
the base address itself. It is also what `current-output-uri()` returns in the
stylesheet; inside `xsl:result-document` that function returns the
document's `href` resolved against it. Without it, `current-output-uri()`
is empty, as it is in functions, global variables and the content of
variables. `"delivery-format"` says what the values are:
`"document"` (the default) gives XML trees you can query further,
`"serialized"` gives text as the output definition says, and `"raw"`
gives the stylesheet's result as it is.
A function item in a raw result is the stylesheet's own, and the query
can call it: one of the stylesheet's declared functions, or an inline
function that calls one or reads a global variable. It runs in the
stylesheet, with the values its global variables had. The server keeps
that transformation in memory until the query ends.

The stylesheet can be stored (`"stylesheet-location"`, a `/database/path`
address), built in the query (`"stylesheet-node"`) or a string
(`"stylesheet-text"`). Imports and `doc()` resolve in the database as
above, with the permissions of the user running the query. The
stylesheet and the documents it names are read when `fn:transform` runs
(decision `fn-transform`), so a stylesheet address computed in the query
works. The query's time and memory limits cover the transformation.

Other options you can use: `"initial-template"`, `"initial-mode"` or
`"initial-function"` with `"function-params"`, `"template-params"`,
`"tunnel-params"`, `"initial-match-selection"`, `"global-context-item"`,
`"static-params"`, `"serialization-params"` (over the stylesheet's
`xsl:output`), `"requested-properties"` and `"post-process"`, a function
each result goes through with its key. Asking for a processor that
supports streaming (`"requested-properties"` with `xsl:supports-streaming`
true) also checks that what the stylesheet declares streamable is
streamable (`err:XTSE3430` if not). A stylesheet given as text has
no address of its own: give `"stylesheet-base-uri"` if it includes or
imports other modules by relative address. A package runs directly
with `"package-name"` (see [Packages](#packages-xsluse-package)); a
requested property Urdr does not have fails with `err:FOXT0001`. A
failure inside the stylesheet raises the stylesheet's own error code,
such as `err:XTDE0700`, with its place in the message, and a stylesheet
that is not stored or that you may not read is `err:FOXT0002`; a query
can catch either with `try`/`catch`.

## Packages (`xsl:use-package`)

A stylesheet can use XSLT 3.0 packages: libraries that say which of
their templates, functions and variables others may use, and let them
override some. Store each package in the collection `packages` of the
database the stylesheet is in, or a collection below it, for example
`/dict/packages/labels.xsl`:

```xml
<xsl:package name="http://example.org/labels" package-version="1.2"
             version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template name="label" visibility="public">…</xsl:template>
</xsl:package>
```

A stylesheet anywhere in that database then names it, with a range of
versions it accepts:

```xml
<xsl:use-package name="http://example.org/labels" package-version="1.*"/>
```

When several stored versions match, the highest is used. The folder is
read with your permissions: a package you may not read is not found,
and the stylesheet fails with `err:XTSE3000`, as for one that is not
stored. A changed package is picked up on the next run. This works for
`fn:transform` in queries too (decision `stylesheet-packages`).

A query can also run a package directly, without a stylesheet that uses
it. Name the package, and the database that stores it with
`"stylesheet-base-uri"`:

```xquery
fn:transform(map {
  "package-name": "http://example.org/labels",
  "package-version": "1.*",
  "stylesheet-base-uri": "/dict/",
  "initial-template": QName("", "label")
})?output
```

Without `"package-version"` the highest stored version runs. Only what
the package declares `visibility="public"` (or `final`) can start the
transformation: another template fails with `err:XTDE0040`. A package
or version that is not stored fails with `err:FOXT0002`.

## Messages and assertions

The text of each `xsl:message` comes back with the result, in the order
the stylesheet made it: the shell prints a `message:` line for each
before the result, `?results=all` over HTTP lists them under
`"messages"`, and the clients hand them over (`transform_with_messages`
in Rust, `onMessage` in TypeScript). A message with markup comes as XML.
Messages arrive also when the run fails, so `xsl:message` with
`terminate="yes"`, which stops the run with its error code
(`err:XTMM9000` unless `error-code` names another), says why.

Warnings come back the same way, among the messages in the order they
were made, as text starting with `warning: `. A mode asks for them with
`warning-on-no-match="yes"` (no template rule matched a node, so the
built-in rule ran) or `warning-on-multiple-match="yes"` (several rules
matched a node equally well, and the last one ran):

```xml
<xsl:mode name="toc" warning-on-no-match="yes"/>
```

`xsl:assert` checks are off unless the request asks for them, as most
XSLT processors leave them off: `\assertions on` in the shell,
`"assertions": true` over HTTP, and `assertions` in the clients. A
failed assertion stops the run with `err:XTMM9001`, or the code it
names, and its message comes back like the others.

## Writing text as it is (`disable-output-escaping`)

When XSLT writes text, it escapes the characters that mean markup, so a
`<` in your text comes out as `&lt;` and the result stays well-formed.
Sometimes you hold markup as text, for example an HTML snippet kept in
an attribute, and want it written as markup. `disable-output-escaping="yes"`
on `xsl:text` or `xsl:value-of` writes that text without escaping:

```xml
<xsl:value-of select="@snippet" disable-output-escaping="yes"/>
```

Use it with care: the result is only well-formed if the text is. The
attribute works for every output method, also inside a
`cdata-section-elements` element, and for streamed transforms. As the
standard says, it has no effect where the text goes into a variable, a
function result or a key rather than into the output; there the text
keeps its escaping. There is no setting for it on the server; it is
always on. From a query, `urdr:unescaped-text($text)` makes such text
([Urdr's own functions](functions.md#text-written-without-escaping-urdrunescaped-text)).
Decision `disable-output-escaping`.

## XPath from a string (`xsl:evaluate`)

`xsl:evaluate` runs an XPath expression that the stylesheet only knows
when it runs, for example one stored in a configuration document:

```xml
<xsl:evaluate xpath="$config/sort-key" context-item="." as="xs:string">
  <xsl:with-param name="lang" select="'cs'"/>
</xsl:evaluate>
```

The expression sees the namespaces declared on the `xsl:evaluate`
element (or those of the `namespace-context` node), its parameters as
variables, and the stylesheet's functions marked
`visibility="public"` or `"final"`. XSLT's own functions such as `key()`,
`current()` and `document()` cannot be called by name in it, as the
standard says. It can look one up and call the result:
`function-lookup(xs:QName('fn:key'), 3)('by-id', 'x', /)`. An expression
that is not valid XPath fails with `err:XTDE3160`. Each different expression
is compiled once per run, so evaluating one expression for many nodes
stays fast.

## Schema-aware stylesheets

A schema-aware stylesheet knows the types a schema gives your data: a
`date` element holds an `xs:date`, not just text, so it can be compared
and sorted as a date, and a result can be checked against the schema
before it leaves. Think of a form whose fields are checked as they are
filled in, rather than read by someone afterwards.

- `xsl:import-schema` brings a schema in, written inside the declaration
  or named by `schema-location`. On the server, `schema-location` names a
  schema stored in a database, as `/database/path` or relative to the
  stylesheet, read with your permissions; it is not downloaded from the
  web.
- The `validation` (`strict`, `lax`, `preserve`, `strip`) and `type`
  attributes check what `xsl:element`, `xsl:attribute`, `xsl:document`,
  `xsl:copy`, `xsl:copy-of`, `xsl:result-document`,
  `xsl:source-document` and literal result elements build or read. The
  default is `strip`: nodes carry no types, as before.
- Patterns and modes can match on types: `schema-element(entry)`,
  `element(*, my:dateType)`, and modes with `typed="strict"` or `"lax"`.
  `input-type-annotations="strip"` drops the types of the source
  documents.

A node that does not fit fails the run with the XSLT error code for it,
such as `err:XTTE1510`. The query function `urdr:validate` does the same
check from XQuery ([Urdr's own functions](functions.md)). Every rule and
error code: [`docs/xslt.md`](../xslt.md#schema-awareness).

## Not yet

- `xsl:source-document` and accumulators in bounded memory.
  Stylesheets that use them run, but read each such document whole. A
  transform whose initial mode is `streamable="yes"` already streams its
  source, stored or sent, on the server, and programs that embed Urdr
  (Rust API only) can stream a file through
  `urdr_xslt::stream::Streamer`. A source that is sent may declare its
  element content and unparsed entities in a `<!DOCTYPE>`, since
  26 Dec 2026 also after a comment. The check the standard asks of a streaming
  processor (are the parts marked streamable really streamable?
  `err:XTSE3430` if not) exists as `CompileOptions::streamability`; the
  server leaves it off, so such stylesheets simply run.
- Some of schema-aware XSLT: following schema location hints
  (`xsi:schemaLocation`) in the documents validated. A hint for a
  namespace the stylesheet's schemas already cover is ignored; a hint
  for any other namespace is still reported as not supported.
- Packages in another database than the stylesheet's.
