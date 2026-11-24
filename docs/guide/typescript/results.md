# Results and output formats

A query's answer is a **sequence of items**: zero, one or many. An item
is either a piece of XML (an element, an attribute, a whole document,
some text) or a plain value (a string, a number, a date), or a map or an
array built in the query. The server turns each item into bytes on its
own, one by one, and sends them; this step is called **serialization**,
and the **output method** decides its form: XML markup, JSON, plain
text, HTML and so on.

Because each item is sent on its own, the client never has to unpack a
wrapper document: three results are three items, each ready to use.

## What a result item holds

`db.query` resolves with `items`, and `db.stream` yields them one at a
time. Each is a `ResultItem`:

| Field or method | What it is |
| --- | --- |
| `item.text()` | The serialized item as a string (UTF-8). |
| `item.json()` | `JSON.parse(item.text())`; use it with the `json` output method. |
| `item.data` | The raw bytes, a `Uint8Array`. |
| `item.kind` | What the item is: `"document"`, `"element"`, `"attribute"`, `"text"`, `"comment"`, `"processing-instruction"`, `"namespace"`, `"atomic"`, `"map"`, `"array"` or `"function"`. |
| `item.typeName` | For plain values (`kind` `"atomic"`), the XML Schema type, such as `"xs:integer"`, `"xs:string"` or `"xs:date"`. Otherwise `undefined`. |

The whole result also says `itemCount`, `elapsedMicros` (the server's
time for the query, in microseconds) and `documentsChanged` (for
update queries).

## Choosing an output method

Set it with the `output` option. When you leave it out, the query's own
choice applies (see below), or `xml` if it makes none. The same query
gives, per item:

| Item | `xml` (default) | `json` | `text` | `adaptive` |
| --- | --- | --- | --- | --- |
| `<title>Moby-Dick</title>` | `<title>Moby-Dick</title>` | `{"title":"Moby-Dick"}` | `Moby-Dick` | `<title>Moby-Dick</title>` |
| `42` (`xs:integer`) | `42` | `42` | `42` | `42` |
| `"x"` (`xs:string`) | `x` | `"x"` | `x` | `"x"` |
| `true()` | `true` | `true` | `true` | `true()` |
| `xs:date("2020-01-01")` | `2020-01-01` | `"2020-01-01"` | `2020-01-01` | `xs:date("2020-01-01")` |
| `map { "a": 1 }` | (error `SENR0001`) | `{"a":1}` | (error `SENR0001`) | `map{"a":1}` |
| attribute `id="b1"` | (error `SENR0001`) | `"b1"` | (error `SENR0001`) | `id="b1"` |

How to pick:

- **`json`, through `queryJson`**, for data your code works with. You
  get JavaScript strings, numbers, booleans, objects and arrays.
- **`xml`** when you want markup: to show it, to store it elsewhere, or
  to hand it to an XML library.
- **`html`** or **`xhtml`** when the result is a web page or a piece of
  one. `html` writes `<br>` rather than `<br/>`, and with the parameter
  `html-version` `5` a whole page starts with `<!DOCTYPE html>`.
- **`text`** for plain text: an element gives just its text, with no
  markup.
- **`adaptive`** for debugging: every item is shown so you can tell its
  type, as a developer would write it.

The `xml` and `text` methods cannot write an attribute, a map or an
array on its own: such a query fails with `err:SENR0001`. Ask for the attribute's value instead
(`//book/@id/string()`), or use `json`.

## JSON: how XML becomes objects

With the `json` method, Urdr turns XML into plain JSON objects rather
than strings of markup, so you can read fields directly:

```ts
await db.queryJson("//book[1]", { context: library });
// [{ book: { "@id": "b1", "@year": "1851", title: "Moby-Dick",
//            author: "Herman Melville", price: "12.50", blurb: "A sailor tells ..." } }]
```

The rules:

| XML | JSON |
| --- | --- |
| `<title>Moby-Dick</title>` | `{"title": "Moby-Dick"}` |
| `<form n="1">dům</form>` | `{"form": {"@n": "1", "#text": "dům"}}`: attributes become `@` members, and the text `#text` |
| `<e><a>1</a><b>2</b><a>3</a></e>` | `{"e": {"a": ["1", "3"], "b": "2"}}`: repeated names become one array |
| `<p>Vidím <hi>nebe</hi>.</p>` | `{"p": {"#text": "Vidím nebe.", "#content": ["Vidím ", {"hi": "nebe"}, "."]}}`: mixed text keeps both its whole text and its parts |

- Values stay strings: `"12.50"`, not `12.5`. Convert in the query
  (`xs:decimal(price)`) or in your code.
- Element names keep their prefix (`"tei:hi"`).
- Whitespace between elements, comments and processing instructions
  are left out.

One trap: an element that occurs once is an object member, but the
same element occurring twice is an array. Code that expects
`shelf.book[0]` breaks when a shelf happens to hold one book. Name such
elements in Urdr's `json-arrays` parameter and they are always arrays:

```ts
await db.queryJson("<shelf><book>a</book></shelf>", {
  parameters: { "Q{urn:urdr:serialization}json-arrays": "book" },
});
// [{ shelf: { book: ["a"] } }]
```

To get the standard W3C form instead, a JSON string holding the XML
markup, set `"Q{urn:urdr:serialization}json-nodes": "w3c"`. The full
mapping is in [`docs/xml/serialization.md`](../../xml/serialization.md).

Often clearer than any mapping: build the exact object in the query
with `map { ... }`, as in [Running queries](queries.md#four-ways-to-run-a-query).
Then the shape is yours, and numbers are numbers.

### Numbers in JSON

JSON numbers become JavaScript `number`s, which hold about 15 to 17
significant digits. Two consequences:

- An integer larger than 2^53 (9,007,199,254,740,991) loses its last
  digits: `xs:integer("123456789012345678901234567890")` arrives as
  `1.2345678901234568e+29`. Send such values as strings
  (`string($n)`), and turn them into `BigInt` in your code.
- `xs:decimal` values such as prices arrive as binary fractions. Fine
  for showing, not for adding up money. Send them as strings, or add
  them up in the query, where decimals are exact.

`NaN` and infinity have no JSON form and fail with `err:SERE0020`.

## Letting the query choose its own format

A query can declare its output itself, which is handy for queries
stored in the database:

```xquery
declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
declare option output:method "json";
declare option output:indent "yes";
map { "count": count(//book) }
```

Without `output`, `db.query` uses what the query declares. A method or
parameter you pass wins over the query's declaration (decision
`output-precedence`), and `queryJson` always sets `json`.

## Serialization parameters

`parameters` fine-tunes the chosen method. Values are always strings;
`"yes"`/`"no"`, `"true"`/`"false"` and `"1"`/`"0"` all work for on and off.

| Parameter | Example | What it does |
| --- | --- | --- |
| `indent` | `"yes"` | Line breaks and indentation, for people to read. Off by default. |
| `omit-xml-declaration` | `"no"` | Starts each XML item with `<?xml version="1.0" encoding="UTF-8"?>`. Items come without it by default. |
| `html-version` | `"5"` | With `html`: write HTML5, `<!DOCTYPE html>` included for a whole page. |
| `doctype-system`, `doctype-public` | `"about:legacy-compat"` | Add a `<!DOCTYPE>` to XML or HTML output. |
| `cdata-section-elements` | `"script code"` | Write the text of these elements as `<![CDATA[...]]>`. |
| `suppress-indentation` | `"p"` | With `indent`, do not indent inside these elements (for mixed text). |
| `json-node-output-method` | `"xml"` | With `json`: write XML as a string of markup in this method (the W3C form). |
| `standalone` | `"yes"` | Add `standalone="yes"` to the XML declaration. |
| `encoding` | `"UTF-8"` | The character encoding. Keep UTF-8: `item.text()` decodes UTF-8. |
| `normalization-form` | `"NFC"` | Unicode normalization of the output. |
| `include-content-type` | `"no"` | With `html`: leave out the `<meta>` content type. |
| `item-separator`, `byte-order-mark`, `escape-uri-attributes`, `undeclare-prefixes`, `media-type`, `version`, `allow-duplicate-names` | | As Serialization 3.1 defines them. |
| `Q{urn:urdr:serialization}json-arrays` | `"book sense"` | Urdr's own: these elements are always JSON arrays. |
| `Q{urn:urdr:serialization}json-nodes` | `"w3c"` | Urdr's own: `direct` (default) or `w3c`. |

An unknown parameter fails with `err:SEPM0017`, and a bad value with
`err:SEPM0016`, before the query runs. The exact rules for each
parameter are in [`docs/xml/serialization.md`](../../xml/serialization.md).

## Working with XML results in TypeScript

When you ask for `xml`, each item is a string of markup. Most
applications either pass it on as is (into a page, a file, a response),
or parse it. Node.js has no XML parser built in; in a browser,
`DOMParser` works:

```ts
const { items } = await db.query("//book[@id = 'b1']", { context: library });
const book = new DOMParser().parseFromString(items[0].text(), "application/xml");
book.querySelector("title")?.textContent; // "Moby-Dick"
```

In Node.js, prefer not to parse at all: let the query return exactly the
values or objects you need, as JSON. When you must parse XML in Node.js,
use a maintained parser package of your choice.

## Turning results into web pages

There are three ways, from simplest to most flexible:

1. **Build the HTML in the query** and ask for `html`:

   ```ts
   const { items } = await db.query(
     `<ul>{ for $b in //book order by $b/title
            return <li><a href="/books/{ $b/@id }">{ string($b/title) }</a></li> }</ul>`,
     { context: library, output: "html" },
   );
   response.end(items[0].text());
   ```

   Text from the data is escaped for you, so a title containing `<`
   cannot break the page.

2. **Run an XSLT stylesheet** stored in the database, when the rendering
   is complex or shared with other tools: see
   [Transforming with XSLT](xslt.md).

3. **Return JSON and render in your own templates** (React, a template
   engine). The database answers data questions, and your application
   owns the look.
