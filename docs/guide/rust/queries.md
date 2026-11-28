# Running queries from Rust

A **query** is a question you send to the database, written in XQuery
(or its smaller subset, XPath). The server runs it next to the data and
sends back only the answer, so you never download a whole document just
to pick one value out of it. This page shows how to run one, what comes
back, how to pass user input safely, and every option a query takes.

It assumes a connection `db` as made in [Connecting](connecting.md).

## Three ways to run a query

| Method | Gives you | Use it when |
| --- | --- | --- |
| `db.query(&query)` | `QueryResult`: every item, collected | The everyday choice. |
| `db.query_stream(&query)` | `QueryStream`: the items one at a time, as they arrive | The result is large, or you want to start passing it on before the query ends, or to cancel it. |
| `db.explain(&query)` | the query plan as text | You want to know *how* the server would run a query, without running it. |

All three take a `Query`. `Query::new(text)` makes one with the
server's defaults, and the builder methods set the rest:

```rust
use urdr_client::Query;

// Strings, numbers and other plain values come back as their text.
let r = db
    .query(&Query::new("//book[@year < 1860]/title/string()").context("library", "books/catalog.xml"))
    .await?;
for item in &r.items {
    println!("{}", item.text()); // Moby-Dick, then Pride and Prejudice
}

// Elements come back as XML text.
let r = db
    .query(&Query::new("//book[@id = 'b3']/title").context("library", "books/catalog.xml"))
    .await?;
r.items[0].text(); // "<title>Middlemarch</title>"
```

## Where the query starts: the context document

A path such as `//book` needs somewhere to start. There are two ways to
give it one:

- **`.context(database, path)`** names one stored document, and the
  query starts there: `.context("library", "books/catalog.xml")`.
- **`doc()` and `collection()`** inside the query name documents
  themselves, with the database first:
  `doc("library/books/catalog.xml")//book` reads one document, and
  `collection("library/books")//book` reads every document in the
  collection and its sub-collections.

```rust
// Every title in every document of the collection.
db.query(&Query::new(r#"collection("library/books")//title/string()"#)).await?;
```

A query that needs a starting point and has none fails with
`err:XPDY0002`. [Searching collections](../collections.md) explains
which `collection()` lookups use indexes and stay fast on large
collections.

Rust's raw strings (`r#"..."#`) are handy for queries: they keep
quotes and backslashes as written.

## What comes back

A query's answer is a **sequence of items**: zero, one or many. An item
is either a piece of XML (an element, an attribute, a whole document,
some text), a plain value (a string, a number, a date), or a map or an
array built in the query. The server turns each item into bytes on its
own, one by one; this step is called **serialization**, and the
**output method** decides its form: XML markup, JSON, plain text, HTML
and so on. Because each item is sent on its own, the client never has
to unpack a wrapper document: three results are three items.

`QueryResult` holds:

| Field | What it is |
| --- | --- |
| `items` | The items, in order: a `Vec<Item>`. |
| `elapsed_micros` | The server's time for the query, in microseconds. |
| `documents_changed` | For update queries, how many stored documents were created, changed, renamed or deleted; 0 otherwise. |

Each `Item` has:

| Field or method | What it is |
| --- | --- |
| `item.text()` | The serialized item as a `String` (bytes that are not UTF-8 become `�`). |
| `item.data` | The raw bytes, a `Vec<u8>`. |
| `item.kind` | What the item is: a `v1::ItemKind` such as `Element`, `Attribute`, `Document`, `Text`, `Atomic` (a plain value), `Map` or `Array`. |
| `item.type_name` | For plain values, the XML Schema type, such as `"xs:integer"`, `"xs:string"` or `"xs:date"`. Empty otherwise. |

An attribute cannot be written out on its own as XML, so
`//book/@id` fails with `err:SENR0001`. Ask for its value instead:
`//book/@id/string()`.

## Choosing an output method

`.output(method)` picks how every item is written. The methods are
`v1::OutputMethod::Xml`, `Json`, `Adaptive`, `Text`, `Html` and
`Xhtml`. Without it, the query's own `declare option output:method`
decides, and XML is used if it says nothing.

**JSON** is the easiest way to get structured data into Rust. Shape the
answer as a map in XQuery, and parse each item with
[`serde_json`](https://docs.rs/serde_json) (add it to your
`Cargo.toml`; the client does not need it):

```rust
use serde::Deserialize;
use urdr_client::v1::OutputMethod;

#[derive(Deserialize)]
struct Book { id: String, title: String, year: i64 }

let r = db
    .query(
        &Query::new(
            r#"for $b in //book order by $b/@year
               return map { "id": string($b/@id), "title": string($b/title), "year": xs:integer($b/@year) }"#,
        )
        .context("library", "books/catalog.xml")
        .output(OutputMethod::Json),
    )
    .await?;
let books: Vec<Book> = r
    .items
    .iter()
    .map(|item| serde_json::from_slice(&item.data))
    .collect::<Result<_, _>>()?;
// Pride and Prejudice (1813), Moby-Dick (1851), Middlemarch (1871)
```

Shaping the answer in XQuery, as the `map { ... }` above does, is
usually better than fetching XML and picking it apart in Rust: the work
happens next to the data, and you get exactly the structure your code
wants. [Results and output formats](../typescript/results.md) in the
TypeScript part explains how XML becomes JSON, how numbers are written
and what each method does; the server does the same for every client.

**HTML** and **XHTML** write elements as web pages expect, and **text**
writes only the text, without markup. `.parameter(name, value)` sets
any further serialization parameter, such as `.parameter("indent",
"no")`; it wins over the query's own `declare option output:...`.

## User input: always as a variable

Never build a query by pasting user input into its text with
`format!`. Someone who types `'] | //secret | //x['` into your search
box would change what the query does, just like SQL injection. Instead,
declare an **external variable** in the query and pass the value
separately. The server then treats it as a value only, whatever it
contains.

```rust
use urdr_client::v1::value_item::Kind;

let r = db
    .query(
        &Query::new(
            "declare variable $name external;
             declare variable $before external;
             //book[contains(lower-case(author), lower-case($name))][@year < $before]/title/string()",
        )
        .context("library", "books/catalog.xml")
        .variable("name", vec![Kind::String("jane".into())])
        .variable("before", vec![Kind::Integer(1900)]),
    )
    .await?;
// Pride and Prejudice
```

`.variable(name, items)` takes the name without the `$` and a list of
items: one item for a single value, several for a sequence, none
(`vec![]`) for the empty sequence. A declared variable that you do not
pass fails with `err:XPDY0002`. A default can be declared in the query:
`declare variable $limit external := 10;`.

### How Rust values arrive

| You pass | The query gets |
| --- | --- |
| `Kind::String(s)` | `xs:string` |
| `Kind::Integer(n)` (an `i64`) | `xs:integer` |
| `Kind::Double(x)` (an `f64`) | `xs:double` |
| `Kind::Boolean(b)` | `xs:boolean` |
| `Kind::Atomic(v1::TypedAtomic { type_name, lexical })` | a value of that type, made from that text. Works for any built-in atomic type: `xs:decimal`, `xs:date`, `xs:dateTime`, `xs:anyURI`, and integers beyond `i64`. |
| `Kind::Xml(text)` | a document node, parsed on the server |
| `Kind::Json(text)` | what `parse-json` makes of the text: a map, an array, a number... |

```rust
use urdr_client::v1::{self, value_item::Kind};

let date = |s: &str| Kind::Atomic(v1::TypedAtomic { type_name: "xs:date".into(), lexical: s.into() });
let r = db
    .query(
        &Query::new("declare variable $d external; $d + xs:dayTimeDuration('P1D')")
            .variable("d", vec![date("2026-01-01")]),
    )
    .await?;
r.items[0].text();      // "2026-01-02"
r.items[0].type_name;   // "xs:date"
```

Prices and other money are best sent as `xs:decimal` written as text
(`type_name: "xs:decimal"`, `lexical: "13.00"`): an `f64` is a binary
fraction and arrives as `xs:double`, where `0.1 + 0.2` is not exactly
`0.3`.

A database or collection name can be a variable too:
`declare variable $shelf external; collection($shelf)//book`.

## Every query option

`Query::new(text)` takes the query text; these methods set the rest:

| Method | Default | What it does |
| --- | --- | --- |
| `.context(database, path)` | none | The stored document the query starts from. |
| `.variable(name, items)` | none | An external variable, as above. Call it once per variable. |
| `.language(v1::QueryLanguage::Xpath)` | XQuery | Runs the text as XPath 3.1: no prolog (`declare ...`), no element constructors, no `where` or `order by`, and no update syntax. Handy when users type their own paths. |
| `.language_version("3.1")` | the server's default (3.1) | A version declared in the query itself (`xquery version "3.1";`) wins. |
| `.output(method)` | the query's own choice, else XML | How each result item is written, as above. |
| `.parameter(name, value)` | none | A further serialization parameter, such as `indent` = `no`. Call it once per parameter. |
| `.timeout_ms(ms)` | none (the server's own limit, 5 minutes by default) | Stops the query after this many milliseconds with `urdr:TIME0001`. It can shorten the server's limit, never lengthen it. |
| `.cores(n)` | 0 (the server's number: its cores, at most four, unless the administrator chose otherwise) | The most threads the query runs long loops on. It can lower the server's number, never raise it; `1` keeps the query on one thread. The result is the same for every number. |

`Query` also has a public field `execute`, the protocol message itself,
for the rare option without a builder method.

## Time limits

A query in a program should usually have a time limit, so a slow query
cannot hold a web request open forever:

```rust
match db.query(&query.timeout_ms(2_000)).await {
    Ok(result) => { /* ... */ }
    Err(e) if e.code() == Some("urdr:TIME0001") => {
        // Too slow: tell the user to narrow the search.
    }
    Err(e) => return Err(e),
}
```

The limit counts on the server, from when the query arrives, and
includes any wait for its turn when the server is busy. The connection
stays usable afterwards.

Keep the limit below the client's own `timeout` (30 seconds by
default), which counts how long the client waits for any answer; see
[Connecting](connecting.md#the-timeout-covers-every-answer-not-only-connecting).

## Large results: streaming

`query` collects every item before it returns. For a result of
thousands of items, `query_stream` hands you each one as it arrives, so
you can write it to a file or an HTTP response without holding them all
in memory:

```rust
{
    let mut stream = db.query_stream(&Query::new(r#"collection("library")//book"#)).await?;
    while let Some(item) = stream.next().await? {
        println!("{}", item.text());
    }
    println!("{:?} µs", stream.elapsed_micros()); // Some(...) once the stream has ended
} // the stream is dropped here, and `db` is free again
```

`next()` returns `Ok(None)` when the query has ended, and an error if
the query failed part-way. After the end, `elapsed_micros()` and
`documents_changed()` give the figures `QueryResult` has.

The stream borrows the client until it is **dropped**, not merely
until it has ended, so the compiler refuses another request on `db`
while the stream is still in scope. Put the loop in a block of its own,
as above, or call `drop(stream)` when you are done with it.

## Cancelling

`stream.cancel().await` stops the query on the server and waits until
it has stopped. It answers `true` if the query was stopped, and `false`
if it had already ended. Items you had not read yet are dropped. The
connection stays open.

**Dropping** a stream before it ends cancels the query too: the client
sends the cancel with its next request and skips whatever the server
still sends for the old one. So leaving a `while let` loop with `break`
or `?` is safe.

Waiting in `next()` can be given up, as in `tokio::select!`, without
losing anything. That is how to put a time limit on the client's side,
or stop when a visitor goes away:

```rust
use std::time::Duration;

let mut stream = db.query_stream(&slow_query).await?;
tokio::select! {
    item = stream.next() => { /* the first item, or the end */ }
    _ = tokio::time::sleep(Duration::from_millis(500)) => {
        let stopped = stream.cancel().await?; // true
    }
}
```

A cancelled query ends on the server with the code `urdr:CANC0001`
(the constant `urdr_client::CANCELLED`); `cancel()` reads that answer
for you, so you do not see it as an error.

## Seeing how a query runs: explain

`explain` returns the plan the server would follow, one step per line,
without running the query. It shows, for example, whether a lookup uses
an index (`IndexScan`) or walks every node (`AxisStep`):

```rust
let plan = db
    .explain(&Query::new("//book[@id = 'b2']/title").context("library", "books/catalog.xml"))
    .await?;
println!("{plan}");
```

```
Path
  Filter
    IndexScan #0 path-index //book
      Value-index @id equal to
        Literal xs:string "b2"
    GeneralComparison =
      AxisStep attribute::id
      Literal xs:string "b2"
  AxisStep child::title
```

The wording is for people and may change between versions; do not
parse it. [Indexes](../indexes.md) explains what to look for.

## Changing data with a query

Queries can also change stored documents, with XQuery Update:

```rust
let r = db
    .query(
        &Query::new(
            r#"declare variable $id external; declare variable $price external;
               replace value of node doc("library/books/catalog.xml")//book[@id = $id]/price with $price"#,
        )
        .variable("id", vec![Kind::String("b2".into())])
        .variable("price", vec![Kind::String("8.99".into())]),
    )
    .await?;
r.documents_changed; // 1
```

The change is saved before `query` returns; `documents_changed` says how
many documents changed. A server runs update queries when
`db.welcome().languages` contains `"XQUF30"`. [Storing and fetching
documents](documents.md#transactions-several-steps-saved-together)
shows how to group several changes into one transaction, and [Changing
documents](../updates.md) covers update queries in depth.

## Query files kept in the database

A long query can live in the database as a stored `.xq` file (see
[Storing and fetching documents](documents.md#binary-files-and-query-files)),
and your program can fetch and run it:

```rust
let text = db.retrieve_document("library", "queries/by-author.xq").await?;
let query = Query::new(&String::from_utf8_lossy(&text));
```

Fetch it once and keep the `Query` (it is `Clone`), rather than
fetching it for each run. Builder methods take the query by value, so
clone it before adding per-run variables: `query.clone().variable(...)`.

## Reference

- The XQuery language itself: [What works today](../what-works.md#the-query-language).
- Urdr's own functions (`ft:search`, `validate:*`, `urdr:*`): [Urdr's own functions](../functions.md).
- Error codes: [Error codes](../errors.md).
