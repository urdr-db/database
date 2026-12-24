# Running queries over HTTP

A **query** is a question you send to the database, written in XQuery
(or its smaller subset, XPath). The server runs it next to the data and
sends back only the answer, so you never download a whole document just
to pick one value out of it. Over HTTP, a query is a `POST` to
`/v1/query` with a small JSON body.

The examples set `CA` as in [Using Urdr over HTTP](connecting.md), use
a password for `curl` to keep them short, and use the `db` helper from
that page in Python.

## A first query

```sh
curl --cacert $CA -u "catalog-app:$URDR_PASSWORD" \
  -H 'Content-Type: application/json' \
  -d '{"query": "//book[@year < 1860]/title/string()",
       "context": {"database": "library", "path": "books/catalog.xml"}}' \
  https://localhost:7878/v1/query
# ["Moby-Dick","Pride and Prejudice"]
```

```python
db.query("//book[@year < 1860]/title/string()", context=("library", "books/catalog.xml"))
# ['Moby-Dick', 'Pride and Prejudice']
```

The body must be sent as `Content-Type: application/json`; anything
else is refused with `415` and `urdr:HTTP0004` (this protects logged-in
browsers from other web sites). Python's `requests` sets it for you
when you pass `json=`.

## Where the query starts: the context document

A path such as `//book` needs somewhere to start. There are two ways to
give it one:

- **`context`** in the body names one stored document, and the query
  starts there: `{"database": "library", "path": "books/catalog.xml"}`.
- **`doc()` and `collection()`** inside the query name documents
  themselves, with the database first:
  `doc("library/books/catalog.xml")//book` reads one document, and
  `collection("library/books")//book` reads every document in the
  collection and its sub-collections.

A query that needs a starting point and has none fails with
`err:XPDY0002`. [Searching collections](../collections.md) explains
which `collection()` lookups stay fast on large collections.

## User input: always as a variable

Never build a query by pasting user input into its text, as in
`f"//book[author = '{name}']"`. Someone who types `'] | //secret | //x['`
would change what the query does, just like SQL injection. Instead,
declare an **external variable** in the query and pass the value in
`variables`. The server then treats it as a value only, whatever it
contains.

```python
db.query(
    """declare variable $author external;
       //book[author = $author]/title/string()""",
    context=("library", "books/catalog.xml"),
    variables={"author": "Jane Austen"},
)
# ['Pride and Prejudice']
```

Give each variable by its name without the `$`. A declared variable
that you do not pass fails with `err:XPDY0002`; a default can be
declared in the query: `declare variable $limit external := 10;`.

### How JSON values arrive

| You send | The query gets |
| --- | --- |
| `"text"` | `xs:string` |
| a whole number, such as `12` | `xs:integer` |
| a number with a fraction or exponent, such as `12.5`, and whole numbers too large for 64 bits | `xs:double` |
| `true` / `false` | `xs:boolean` |
| `null` | the empty sequence |
| an array, such as `["b1", "b3"]` | a sequence of those items |
| `{"type": "xs:date", "value": "1851-10-18"}` | a value of that type, made from that text. Works for any built-in atomic type: `xs:decimal`, `xs:dateTime`, `xs:anyURI` and so on. |
| `{"xml": "<note>hi</note>"}` | a document node, parsed on the server |
| `{"json": "{\"a\": [1, 2]}"}` | what `parse-json` makes of the text: a map, an array, a number... |

```python
db.query(
    """declare variable $ids external;
       declare variable $before external;
       declare variable $price external;
       //book[@id = $ids][xs:date(@year || "-01-01") < $before][price < $price]/title/string()""",
    context=("library", "books/catalog.xml"),
    variables={
        "ids": ["b1", "b3"],
        "before": {"type": "xs:date", "value": "1900-01-01"},
        "price": {"type": "xs:decimal", "value": "13.00"},
    },
)
# ['Moby-Dick']
```

Prices and other money are best sent as `xs:decimal` written as text,
as above: a JSON number with a fraction arrives as `xs:double`, a binary
fraction where `0.1 + 0.2` is not exactly `0.3`.

## What comes back

A query's answer is a **sequence of items**: zero, one or many. Each
item is a piece of XML (an element, a whole document), a plain value (a
string, a number, a date), or a map or array built in the query. The
`Accept` header chooses how the sequence is written.

### JSON (the default)

A JSON array with one member per item. Plain values become JSON
strings, numbers and booleans; maps and arrays become objects and
arrays; elements become objects:

```python
db.query("//book[@id = 'b3']", context=("library", "books/catalog.xml"))
# [{'book': {'@id': 'b3', '@year': '1871', 'title': 'Middlemarch',
#            'author': 'George Eliot', 'price': '14.00', 'blurb': 'Lives and ...'}}]
```

Attributes get an `@` in front, and a child element that occurs once
is a single value. When it can occur several times, list it in
`?arrays=` so it is always an array, and your code can always read
`book[0]`:

```python
db.request("POST", "/query?arrays=book",
           json={"query": "/catalog", "context": {"database": "library", "path": "books/catalog.xml"}}).json()
# [{'catalog': {'book': [{'@id': 'b1', ...}, {'@id': 'b2', ...}, {'@id': 'b3', ...}]}}]
```

`?json=w3c` gives each element as a string of its XML instead:
`["<title>Middlemarch</title>"]`. The full mapping is in
[the serialization reference](../../xml/serialization.md#xml-as-plain-json).

Turning XML into objects works, but **shaping the answer in the query
is usually better**: build exactly the objects your program wants with
`map { ... }`, and the work happens next to the data:

```python
db.query(
    """for $b in //book order by $b/@year
       return map { "id": string($b/@id), "title": string($b/title),
                    "year": xs:integer($b/@year), "price": string($b/price) }""",
    context=("library", "books/catalog.xml"),
)
# [{'id': 'b2', 'title': 'Pride and Prejudice', 'year': 1813, 'price': '9.99'}, ...]
```

The price is sent as a string here on purpose: as a JSON number,
`12.50` would arrive as `12.5`, and `9.99` as a binary fraction in most
languages.

### XML

With `Accept: application/xml` the answer is one XML document, whatever
the query returns. Each item is wrapped in an `item` element that says
what kind of item it is:

```sh
curl --cacert $CA -u "catalog-app:$URDR_PASSWORD" -H 'Accept: application/xml' \
  -H 'Content-Type: application/json' \
  -d '{"query": "//book[@id = \"b3\"]/title", "context": {"database": "library", "path": "books/catalog.xml"}}' \
  https://localhost:7878/v1/query
# <r:results xmlns:r="urn:urdr:results"><r:item kind="element"><title>Middlemarch</title></r:item></r:results>
```

### Raw: a page, a text or a CSV file

With `?output=raw` the whole result is written as one file, the way the
query itself declares, with the matching `Content-Type`. That is how a
query makes an HTML report or a CSV export. The query declares its
output with `declare option output:...`, after declaring the `output`
prefix (XQuery does not declare it for you):

```python
r = db.request("POST", "/query?output=raw", json={"query": """
    declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
    declare option output:method "text";
    declare option output:item-separator "&#10;";
    doc("library/books/catalog.xml")//book ! string-join((@id, title, price), ",")
"""})
r.headers["Content-Type"]  # 'text/plain; charset=UTF-8'
print(r.text)
# b1,Moby-Dick,12.50
# b2,Pride and Prejudice,9.99
# b3,Middlemarch,14.00
```

`"html"` answers `text/html`, `"xml"` (or no declaration)
`application/xml`, and `"json"` `application/json`. The answer carries
headers that keep a browser from running scripts in such a page.

## Every query option

The JSON body takes:

| Field | Default | What it does |
| --- | --- | --- |
| `query` | (required) | The query text. |
| `context` | none | `{"database": ..., "path": ...}` of the stored document the query starts from. |
| `variables` | none | External variables by name, as above. |
| `language` | `"xquery"` | `"xpath"` runs the text as XPath 3.1: no prolog (`declare ...`), no element constructors and no update syntax. Handy when users type their own paths. |
| `timeout_ms` | none (the server's own limit, 5 minutes by default) | Stops the query after this many milliseconds with `504` and `urdr:TIME0001`. It can shorten the server's limit, never lengthen it. |
| `cores` | 0 (the server's number: its cores, at most four, unless the administrator chose otherwise) | The most threads the query runs long loops on. It can lower the server's number, never raise it; `1` keeps the query on one thread. The result is the same for every number. |
| `timezone` | the server's (UTC unless configured) | The timezone of dates and times written without one, such as `"+01:00"`; `current-dateTime()` reports it. |

And the address takes `?arrays=`, `?json=w3c` and `?output=raw`, as
above.

## Time limits

A query in a script or web service should usually have a time limit:

```python
try:
    db.query(search, context=("library", "books/catalog.xml"), timeout_ms=2000)
except UrdrError as e:
    if e.code == "urdr:TIME0001":
        ...  # too slow: narrow the search
    else:
        raise
```

The helper's own `timeout` (60 seconds) is how long Python waits for any
answer; keep `timeout_ms` below it, so the server stops the query and
says so, rather than Python giving up first. If your program does close
the connection before the answer came, the server stops the query, and a
transformation too, instead of working on for nobody.
The whole answer is made before it is sent, under the server's limits
on memory (2 GiB) and result size (256 MiB): for very large results,
page through them (`subsequence(..., $start, 100)`) or use a client that
streams.

## Changing data with a query

Queries can also change stored documents, with XQuery Update:

```python
r = db.request("POST", "/query", json={
    "query": """declare variable $id external; declare variable $price external;
                replace value of node doc("library/books/catalog.xml")//book[@id = $id]/price
                with $price""",
    "variables": {"id": "b2", "price": "8.99"},
})
r.headers["Urdr-Documents-Changed"]  # '1'
```

The change is saved before the answer comes; the header
`Urdr-Documents-Changed` says how many documents changed. Each update
query is saved as a whole or not at all. [Storing and fetching
documents](documents.md#transactions-several-steps-saved-together)
shows how to group several requests into one transaction, and
[Changing documents](../updates.md) covers update queries in depth.

## Running an XSLT stylesheet

`POST /v1/transform` runs a stylesheet stored in the database (see
[Running XSLT stylesheets](../xslt.md)). With the stylesheet
`xsl/book.xsl` of
[the TypeScript XSLT page](../typescript/xslt.md#a-stylesheet-to-work-with)
stored in `library`:

```python
r = db.request("POST", "/transform", json={
    "stylesheet": {"database": "library", "path": "xsl/book.xsl"},
    "source": {"database": "library", "path": "books/catalog.xml"},
    "parameters": {"id": "b1"},
})
r.headers["Content-Type"]  # 'text/html; charset=utf-8'
r.text                     # '<!DOCTYPE html>\n<html>\n  <head>...'
```

`parameters` are written like query variables. Either `stylesheet` or
`source` may add `"text"` to send a draft instead of the stored one,
`timeout_ms` limits the time and `cores` the threads, as for a query. A stylesheet that writes several files
with `xsl:result-document` returns only the main one, and says how many
more in the header `Urdr-Result-Documents`; add `?results=all` to get
all of them as JSON, with the text of each `xsl:message`. With the
stylesheet `xsl/site.xsl` of
[the Rust XSLT page](../rust/xslt.md#a-page-per-book-several-results),
which writes a page per book:

```python
r = db.request("POST", "/transform?results=all", json={
    "stylesheet": {"database": "library", "path": "xsl/site.xsl"},
    "source": {"database": "library", "path": "books/catalog.xml"},
})
for result in r.json()["results"]:
    print(result["href"] or "(main)", result["media_type"])
# (main) text/html
# books/b1.html text/html
# books/b2.html text/html
# books/b3.html text/html
r.json()["messages"]  # ['writing 3 pages']
```

Each result's `data` is its text. `href` is exactly what the stylesheet
wrote; if the stylesheet is not your own, check it before using it as a
file path, so `../` cannot write outside your folder.

A stylesheet that stops itself with `xsl:message terminate="yes"`
fails with `400` and `err:XTMM9000`; the message is in the error's
`message`, here `"no book zz"`.

## Checking a document against a schema

`POST /v1/validate` checks a stored document, or a text, against its
XML Schema, RELAX NG, Schematron or DTD, without storing anything (see
[Checking documents against a schema](../validation.md)):

```python
report = db.request("POST", "/validate", json={
    "database": "archive", "path": "letters/1850/b.xml",
    "text": draft,  # leave out to check the stored document
}).json()
report["status"]  # 'valid', 'invalid' or 'no-schema'
for issue in report["issues"]:
    print(issue["path"], issue["message"])
```

## Reference

- Every field and option: [HTTP API reference](../../http-api.md#queries).
- The XQuery language itself: [What works today](../what-works.md#the-query-language).
- Urdr's own functions (`ft:search`, `validate:*`, `urdr:*`): [Urdr's own functions](../functions.md).
