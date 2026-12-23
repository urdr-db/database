# Example: a catalog tool

This page puts the rest of this part of the guide together in one small
program: a command-line tool that reads and changes the book catalog in
Urdr. It uses only `urdr-client` and Tokio, so you can run it as it is,
and then move the same calls into a web service (Axum, Actix) or a
batch job.

It has three commands:

| Command | What it does |
| --- | --- |
| `catalog list [AUTHOR]` | Prints the matching books as JSON, one per line, shaped by the query. |
| `catalog page ID FILE` | Writes one book as a web page, rendered by a stored XSLT stylesheet. |
| `catalog price ID PRICE` | Changes one price in the stored catalog. |

And it shows the habits worth keeping in any program:

- **settings from the environment**, and no password in the code;
- **its own user**, with only the rights it needs;
- **user input only as variables**, never pasted into query text;
- **a time limit** on every read;
- **retrying write conflicts**, and **clear errors** with their codes;
- **closing** the connection at the end.

## Before you start

You need a running server ([Getting started](../getting-started.md)),
the `library` database with `books/catalog.xml` from
[Your first database](../first-database.md), and the stylesheet
`xsl/book.xsl` from [Transforming with XSLT](xslt.md#a-stylesheet-to-work-with).
Then, as `admin`, make a user for the tool that may read and write
`library` and nothing else, in the shell:

```
urdr> \create-user catalog-app
urdr> \grant write library to user catalog-app
```

or from Rust, as in [Connecting](connecting.md#which-user-should-the-program-log-in-as).

Set up a project:

```sh
cargo new catalog && cd catalog
cargo add tokio --features macros,rt-multi-thread
cargo add urdr-client --git https://github.com/urdr-db/database --tag v0.4.0
```

## The program

Replace `src/main.rs` with this:

```rust
// catalog: a small command-line tool over the library database.
use std::process::ExitCode;
use std::time::Duration;

use urdr_client::v1::{self, OutputMethod, value_item::Kind};
use urdr_client::{Client, ClientError, ConnectOptions, Query, Transform};

const USAGE: &str = "usage:
  catalog list [AUTHOR]    books as JSON, one per line
  catalog page ID FILE     one book as a web page
  catalog price ID PRICE   change a book's price";

const CATALOG: &str = "books/catalog.xml";

// --- Connecting, with settings from the environment ----------------------

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

async fn connect() -> Result<Client, ClientError> {
    let password = std::env::var("URDR_PASSWORD")
        .map_err(|_| ClientError::Config("set URDR_PASSWORD".into()))?;
    let ca_pem = match std::env::var("URDR_CA") {
        Ok(path) => Some(std::fs::read(path)?), // a self-signed server.crt
        Err(_) => None,                         // a certificate the system trusts
    };
    Client::connect(&ConnectOptions {
        ca_pem,
        client_name: "catalog".into(),
        ..ConnectOptions::new(
            &env("URDR_ADDRESS", "localhost:7878"),
            &env("URDR_USER", "catalog-app"),
            &password,
        )
    })
    .await
}

fn string(s: &str) -> Vec<Kind> {
    vec![Kind::String(s.into())]
}

// --- The three commands ----------------------------------------------------

/// Books whose author contains `author`, as JSON shaped by the query.
async fn list(db: &mut Client, author: &str) -> Result<(), ClientError> {
    let query = Query::new(
        r#"declare variable $author as xs:string external;
           for $b in //book[contains(lower-case(author), lower-case($author))]
           order by $b/@year
           return map {
             "id": string($b/@id), "title": string($b/title),
             "author": string($b/author), "year": xs:integer($b/@year),
             "price": xs:decimal($b/price)
           }"#,
    )
    .context("library", CATALOG)
    .variable("author", string(author))
    .output(OutputMethod::Json)
    .timeout_ms(2_000);

    let mut stream = db.query_stream(&query).await?;
    while let Some(item) = stream.next().await? {
        println!("{}", item.text());
    }
    Ok(())
}

/// One book rendered by the stored stylesheet xsl/book.xsl.
async fn page(db: &mut Client, id: &str, file: &str) -> Result<(), ClientError> {
    let run = Transform::stored("library", "xsl/book.xsl")
        .source("library", CATALOG)
        .param("id", string(id))
        .timeout_ms(5_000);
    let mut messages = Vec::new();
    let results = match db.transform_with_messages(&run, &mut messages).await {
        Err(e) if e.code() == Some("err:XTMM9000") => {
            // The stylesheet stopped itself; its message says why.
            let why = messages.last().cloned().unwrap_or_default();
            return Err(ClientError::Config(why));
        }
        other => other?,
    };
    std::fs::write(file, &results[0].data)?;
    println!("wrote {file} ({})", results[0].media_type);
    Ok(())
}

/// Changes one price in a transaction, retrying write conflicts.
async fn price(db: &mut Client, id: &str, price: &str) -> Result<(), ClientError> {
    let decimal = Kind::Atomic(v1::TypedAtomic {
        type_name: "xs:decimal".into(),
        lexical: price.into(),
    });
    let update = Query::new(
        r#"declare variable $id external; declare variable $price external;
           replace value of node doc("library/books/catalog.xml")//book[@id = $id]/price with $price"#,
    )
    .variable("id", string(id))
    .variable("price", vec![decimal]);

    let mut attempt = 1;
    loop {
        let mut tx = db.begin("library").await?;
        let changed = match tx.query(&update).await {
            Ok(r) => tx.commit().await.map(|()| r.documents_changed),
            Err(e) => {
                let _ = tx.rollback().await; // a conflict has rolled it back already
                Err(e)
            }
        };
        match changed {
            Err(e) if e.code() == Some("urdr:TXN0001") && attempt < 5 => {
                tokio::time::sleep(Duration::from_millis(20 << attempt)).await;
                attempt += 1;
            }
            Err(e) => return Err(e),
            Ok(n) => {
                println!("price of {id} is now {price} ({n} document changed)");
                return Ok(());
            }
        }
    }
}

// --- Main: run one command, then close ------------------------------------

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if !matches!(args.as_slice(), ["list"] | ["list", _] | ["page", _, _] | ["price", _, _]) {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }

    let mut db = match connect().await {
        Ok(db) => db,
        Err(e) => {
            eprintln!("cannot reach the database: {e}");
            return ExitCode::from(3);
        }
    };
    let done = match args.as_slice() {
        ["list"] => list(&mut db, "").await,
        ["list", author] => list(&mut db, author).await,
        ["page", id, file] => page(&mut db, id, file).await,
        ["price", id, new_price] => price(&mut db, id, new_price).await,
        _ => unreachable!("checked above"),
    };
    let _ = db.close().await;

    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("catalog: {e}");
            ExitCode::FAILURE
        }
    }
}
```

## Running it

```sh
export URDR_PASSWORD='the password of catalog-app'
export URDR_CA=urdr-data/tls/server.crt   # only for a self-signed server
cargo build --release
```

```
$ target/release/catalog list jane
{"id":"b2","title":"Pride and Prejudice","author":"Jane Austen","year":1813,"price":9.99}

$ target/release/catalog page b1 b1.html
wrote b1.html (text/html)

$ target/release/catalog price b2 7.50
price of b2 is now 7.50 (1 document changed)

$ target/release/catalog price b2 abc
catalog: err:FORG0001: $price: 'abc' is not a valid xs:decimal

$ target/release/catalog page zz zz.html
catalog: no book zz
```

`URDR_ADDRESS` (default `localhost:7878`) and `URDR_USER` (default
`catalog-app`) choose another server or user. The exit code is 0 when
the command worked, 1 when it failed, 2 for a wrong command line and 3
when the database could not be reached, so scripts can tell them apart.

## What each part does

**Connecting.** `connect` reads the settings from the environment and
fills in the rest of `ConnectOptions` with its defaults. Without
`URDR_CA` the client trusts the certificates the operating system
trusts, which is right for a server with a certificate from Let's
Encrypt or your university. `client_name` names the tool to the server.

**`list`.** The author typed on the command line reaches the query only
as the variable `$author`, so whatever it contains, it cannot change
the query. The query itself builds the JSON objects with `map { ... }`,
so Rust only prints them; with `serde_json` you would parse them into a
struct instead ([Running queries](queries.md#choosing-an-output-method)).
The query streams its items, which costs nothing here but keeps memory
flat if the catalog grows to thousands of books. `timeout_ms(2_000)`
stops a search that takes too long.

**`page`.** The stylesheet is stored in the database and runs on the
server. The book's id is a stylesheet parameter, passed as a value like
a query variable. When there is no such book, the stylesheet stops
itself with `xsl:message terminate="yes"`, which arrives as
`err:XTMM9000`; `transform_with_messages` has already collected the
message's text, so the tool prints that instead of the code.

**`price`.** The new price is sent as an `xs:decimal` written as text,
so `7.50` is exactly 7.50 and not a binary fraction. The update runs in
a transaction and is tried again, up to five times with a growing
pause, if another writer changed the catalog at the same moment
(`urdr:TXN0001`). A single update query is saved as a whole anyway; the
transaction is there to show where you would add more steps, such as
writing a change log next to the catalog, that must be saved together
with it. A book that does not exist makes the update fail with
`err:XUDY0027` ("the target of replace value of node is empty").

**Errors.** Each command returns `Result<(), ClientError>`, so `?`
passes any failure up to `main`, which prints it with its code and
picks the exit code. Error codes that the tool expects, such as
`err:XTMM9000`, are handled where they happen; everything else is shown
as the server said it.

**Closing.** `main` closes the connection before it exits, whether the
command worked or not.

## Where to go from here

- **A web service.** Keep one `Client` per worker, or a few behind a
  `tokio::sync::Mutex`, opened at start
  ([one request at a time](connecting.md#one-request-at-a-time)), and
  reopen it when it is lost ([reconnecting](errors.md#reconnecting)).
  Map error codes to HTTP statuses
  ([as here](errors.md#turning-errors-into-http-answers)), and let the
  version of a document travel as an `ETag` for
  [safe saving](documents.md#saving-safely-when-several-people-edit).
- **A long batch job.** The client waits as long as the server needs
  ([How long a request may take](connecting.md#how-long-a-request-may-take)),
  but the server stops a query after 5 minutes by default
  (`query_time` in [Configuration](../configuration.md)). Use `import` for loading folders
  ([Loading a folder](documents.md#loading-a-folder)).
- **Every call** is listed in the [Client reference](reference.md).
