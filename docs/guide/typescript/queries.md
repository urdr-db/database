# Running queries from TypeScript

A **query** is a question you send to the database, written in XQuery
(or its smaller subset, XPath). The server runs it next to the data and
sends back only the answer, so you never download a whole document just
to pick one value out of it. This page shows the four ways to run one,
how to pass user input safely, and every option a query takes.

It assumes a connection `db` as made in [Connecting](connecting.md).

## Four ways to run a query

| Method | Gives you | Use it when |
| --- | --- | --- |
| `db.queryJson(q, options)` | `unknown[]`: each result item parsed as JSON | You want plain JavaScript values: strings, numbers, objects. The everyday choice. |
| `db.query(q, options)` | `{ items, itemCount, elapsedMicros, documentsChanged }` | You want the items as text (XML, HTML) or need to know each item's kind or type. |
| `db.stream(q, options)` | an async generator of items | The result is large, or you want to start sending it on before the query ends. |
| `db.explain(q, options)` | the query plan as text | You want to know *how* the server would run a query, without running it. |

```ts
const library = { database: "library", path: "books/catalog.xml" };

// Strings, numbers and booleans come back as JavaScript values.
await db.queryJson("//book[@year < 1860]/title/string()", { context: library });
// ["Moby-Dick", "Pride and Prejudice"]

// Maps and arrays built in XQuery come back as objects and arrays.
await db.queryJson(
  `for $b in //book order by $b/@year
   return map { "id": string($b/@id), "title": string($b/title), "year": xs:integer($b/@year) }`,
  { context: library },
);
// [{ id: "b2", title: "Pride and Prejudice", year: 1813 }, { id: "b1", ... }, ...]

// Elements come back as XML text with query().
const { items } = await db.query("//book[@id = 'b3']/title", { context: library });
items[0].text(); // "<title>Middlemarch</title>"
```

Shaping the answer in XQuery, as the `map { ... }` above does, is
usually better than fetching XML and picking it apart in TypeScript:
the work happens next to the data, and you get exactly the objects your
code wants. [Results and output formats](results.md) explains each
format.

## Where the query starts: the context document

A path such as `//book` needs somewhere to start. There are two ways to
give it one:

- **`context`** names one stored document, and the query starts there:
  `{ context: { database: "library", path: "books/catalog.xml" } }`.
- **`doc()` and `collection()`** inside the query name documents
  themselves, with the database first:
  `doc("library/books/catalog.xml")//book` reads one document, and
  `collection("library/books")//book` reads every document in the
  collection and its sub-collections.

```ts
// Every title in every document of the collection.
await db.queryJson('collection("library/books")//title/string()');
```

A query that needs a starting point and has none fails with
`err:XPDY0002`. [Searching collections](../collections.md) explains
which `collection()` lookups use indexes and stay fast on large
collections.

## User input: always as a variable

Never build a query by pasting user input into its text. Someone who
types `'] | //secret | //x['` into your search box would change what
the query does, just like SQL injection. Instead, declare an **external
variable** in the query and pass the value separately. The server then
treats it as a value only, whatever it contains.

```ts
const query = `
  declare variable $author as xs:string external;
  //book[author = $author]/title/string()`;

await db.queryJson(query, { context: library, variables: { author: "Jane Austen" } });
// ["Pride and Prejudice"]
```

Give a variable in `variables` by its name without the `$`. A variable
in a namespace is named `Q{uri}local`, such as `"Q{urn:example}word"` for
`$e:word` when `e` is bound to `urn:example`; stylesheet `parameters`
are named the same way. A declared
variable that you do not pass fails with `err:XPDY0002`; one you pass
that the query does not declare is ignored. A default can be declared
in the query: `declare variable $limit external := 10;`.

### How JavaScript values arrive

| You pass | The query gets |
| --- | --- |
| `"text"` | `xs:string` |
| a whole `number`, such as `12` | `xs:integer` |
| any other `number`, such as `12.5` | `xs:double` |
| a `bigint`, such as `12n` | `xs:integer` (any size) |
| `true` / `false` | `xs:boolean` |
| `{ type: "xs:date", lexical: "1851-10-18" }` | a value of that type, made from that text. Works for any built-in atomic type: `xs:decimal`, `xs:dateTime`, `xs:anyURI` and so on. |
| `{ xml: "<note>hi</note>" }` | a document node, parsed on the server |
| `{ json: '{"a": [1, 2]}' }` | what `parse-json` makes of the text: a map, an array, a number... |
| an array of the above, such as `["a", "b"]` | a sequence of those items |
| `[]` | the empty sequence |

```ts
await db.queryJson(
  `declare variable $ids external;          (: a sequence of strings :)
   declare variable $before as xs:date external;
   declare variable $price as xs:decimal external;
   //book[@id = $ids][xs:date(@year || "-01-01") < $before][price < $price]/title/string()`,
  {
    context: library,
    variables: {
      ids: ["b1", "b3"],
      before: { type: "xs:date", lexical: "1900-01-01" },
      price: { type: "xs:decimal", lexical: "13.00" },
    },
  },
);
// ["Moby-Dick"]
```

Prices and other money are best sent as `xs:decimal` written as text, as
above: a JavaScript `number` is a binary fraction and arrives as
`xs:double`, where `0.1 + 0.2` is not exactly `0.3`.

A database or collection name can be a variable too:
`declare variable $shelf external; collection($shelf)//book`.

## Every query option

All four methods take the same options (`queryJson` sets `output`
itself):

| Option | Default | What it does |
| --- | --- | --- |
| `context` | none | `{ database, path }` of the stored document the query starts from. |
| `variables` | none | External variables by name, as above. |
| `language` | `"xquery"` | `"xpath"` runs the text as XPath 3.1: no prolog (`declare ...`), no element constructors, no `where` or `order by`, and no update syntax. Handy when users type their own paths. |
| `languageVersion` | the server's default (3.1) | Such as `"3.1"`. A version declared in the query itself (`xquery version "3.1";`) wins. |
| `output` | the query's own choice, else `"xml"` | How each result item is written: `"xml"`, `"json"`, `"adaptive"`, `"text"`, `"html"` or `"xhtml"`. See [Results and output formats](results.md). |
| `parameters` | none | Further serialization parameters as strings, such as `{ indent: "yes" }`. See [Results](results.md#serialization-parameters). |
| `timeoutMs` | none (the server's own limit, 5 minutes by default) | Stops the query after this many milliseconds with `urdr:TIME0001`. It can shorten the server's limit, never lengthen it. |
| `cores` | 0 (the server's number: its cores, at most four, unless the administrator chose otherwise) | The most threads the query runs long loops on. It can lower the server's number, never raise it; `1` keeps the query on one thread. The result is the same for every number. |
| `signal` | none | An `AbortSignal`: aborting it cancels the query on the server. |

## Time limits

A query in an application should usually have a time limit, so a slow
query cannot hold a web request open forever:

```ts
try {
  await db.queryJson(query, { context: library, timeoutMs: 2_000 });
} catch (e) {
  if (e instanceof UrdrError && e.code === "urdr:TIME0001") {
    // Too slow: tell the user to narrow the search.
  } else throw e;
}
```

The limit counts on the server, from when the query arrives, and
includes any wait for its turn when the server is busy. The connection
stays usable afterwards.

## Large results: streaming

`query` and `queryJson` collect every item before they resolve. For a
result of thousands of items, `stream` hands you each one as it arrives,
so you can write it to a file or an HTTP response without holding them
all in memory.

```ts
for await (const item of db.stream('collection("library")//book', { output: "xml" })) {
  response.write(item.text() + "\n");
}
```

Items arrive as fast as the server sends them, and the client keeps
the ones your loop has not reached yet, so a very slow consumer still
ends up holding them. Leaving the loop early with `break` stops reading
but does not stop the query on the server; to stop it there too, cancel
it (next section).

When the stream ends, the generator *returns* a summary, which
`for await` throws away. To read it, call `next()` yourself:

```ts
const it = db.stream(query, { context: library });
for (let r = await it.next(); ; r = await it.next()) {
  if (r.done) {
    console.log(`${r.value.itemCount} items in ${r.value.elapsedMicros} µs`);
    break;
  }
  console.log(r.value.text());
}
```

## Cancelling

Pass an `AbortSignal`, and abort it to stop the query on the server. The
promise (or the stream) then rejects with an `UrdrError` whose code is
`urdr:CANC0001`, unless the query finished first. A signal that is
already aborted rejects at once with its own reason, and nothing is
sent. Either way the connection stays open.

```ts
const controller = new AbortController();
const running = db.query(longQuery, { signal: controller.signal });
setTimeout(() => controller.abort(), 500);
await running.catch((e) => console.log("stopped:", e));
```

Two common uses:

- **The visitor went away.** In a web server, cancel the query when the
  HTTP request closes:
  `request.on("close", () => controller.abort())`.
- **Typing in a search box.** Cancel the previous search when a new
  keystroke arrives, so only the latest one runs.

`AbortSignal.timeout(2000)` makes a signal that aborts by itself; it
works like `timeoutMs`, but on the client's clock.

## Seeing how a query runs: explain

`explain` returns the plan the server would follow, one step per line,
without running the query. It shows, for example, whether a lookup uses
an index (`IndexScan`) or walks every node (`AxisStep`):

```ts
console.log(await db.explain("//book[@id = 'b2']/title", { context: library }));
```

The wording is for people and may change between versions; do not parse
it. [Indexes](../indexes.md) explains what to look for.

## Changing data with a query

Queries can also change stored documents, with XQuery Update:

```ts
const r = await db.query(
  `declare variable $id external; declare variable $price external;
   replace value of node doc("library/books/catalog.xml")//book[@id = $id]/price with $price`,
  { variables: { id: "b2", price: "8.50" } },
);
r.documentsChanged; // 1
```

The change is saved before the promise resolves; `documentsChanged`
says how many documents changed. `db.supportsUpdates` says whether the
server runs update queries at all. [Storing and fetching
documents](documents.md#transactions-several-steps-saved-together)
shows how to group several changes into one transaction, and [Changing
documents](../updates.md) covers update queries in depth.

## Query files kept in the database

A long query can live in the database as a stored `.xq` file (see
[Storing and fetching documents](documents.md#binary-files-and-query-files)),
and your application can fetch and run it:

```ts
const text = await db.retrieveDocumentText("library", "queries/by-author.xq");
await db.queryJson(text, { context: library, variables: { author: "George Eliot" } });
```

Fetch it once and keep the text, rather than fetching it for each run.

## Reference

- The XQuery language itself: [What works today](../what-works.md#the-query-language).
- Urdr's own functions (`ft:search`, `validate:*`, `urdr:*`): [Urdr's own functions](../functions.md).
- Error codes: [Error codes](../errors.md).
