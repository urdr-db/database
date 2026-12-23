# Errors and lost connections

Every call of the Rust client returns `Result<_, ClientError>`. Things
go wrong in three different ways, and a program should treat them
differently:

1. **The server said no** to one request: a query has a typo, a
   document is missing, a save came too late. The connection is fine;
   only that request failed. These are `ClientError::Server`, carrying
   a `ServerError` with a code.
2. **The connection broke**: the server restarted, the network dropped,
   or the server did not answer in time. These are `ClientError::Closed`
   and `ClientError::Io` (and `Tls` while connecting). Open a new
   connection.
3. **The client refused** before sending anything: an argument is wrong
   (a password shorter than 8 characters, an empty expected version),
   or the server is too old for a feature. These are
   `ClientError::Config`, whose message says what is wrong.

## The variants of `ClientError`

| Variant | Means | The connection afterwards |
| --- | --- | --- |
| `Server(ServerError)` | The server answered with an error code. | Usable, unless `fatal` is `true`. |
| `Config(String)` | Bad options or arguments, found before anything was sent; or the server lacks the feature. | Usable. |
| `Io(String)` | The network failed, the server vanished, or connecting and logging in took longer than the client's `timeout`. | Do not use it again: open a new one. |
| `Tls(String)` | TLS failed, such as an untrusted certificate. | There is none. |
| `Auth(String)` | The login failed on the client's side, such as a server that could not prove it knows your credential. | There is none. |
| `Protocol(String)` | The server sent something the client did not expect. | Do not use it again. |
| `Closed` | The server closed the connection. | Gone. |

`ClientError` implements `std::error::Error` and `Display`, so it works
with `?`, `Box<dyn Error>`, `anyhow` and the like. It is `Clone`, and
an `std::io::Error` converts into it (as `Io`), so `?` on
`std::fs::read` works inside a function that returns `ClientError`.

## The server's errors: `ServerError`

```rust
use urdr_client::{ClientError, Query};

match db.query(&Query::new("//book[")).await {
    Err(ClientError::Server(e)) => {
        e.code;    // "err:XPST0003"
        e.message; // "expected an expression, found end of query"
        e.span;    // Some((1, 8, 1, 8)): start line, start column, end line, end column
        e.fatal;   // false: the connection is still usable
    }
    other => { /* ... */ }
}
```

| Field or method | What it is |
| --- | --- |
| `code` | The error's short name with its prefix. `err:` codes are the W3C's own, the same in every XQuery and XSLT processor; `urdr:` codes are Urdr's. |
| `message` | A sentence saying what went wrong. Fine to log; think twice before showing it to the public, as it can contain parts of your query. |
| `span` | For query errors, where in the query it happened (lines and columns from 1). `None` otherwise. |
| `fatal` | `true` if the server closed the connection after this error, such as a failed login. Almost always `false`. |
| `namespace_uri` | The namespace of the code, if you need it. |
| `is_version_conflict()` | `true` for `urdr:RES0004`: a [safe save](documents.md#saving-safely-when-several-people-edit) came too late. |
| `is_server_busy()` | `true` for `urdr:LIMT0005`: the server was busy, nothing was changed, and sending the same request again later may succeed. |

`ClientError::code()` gives the code straight from a `ClientError`
(`None` for the other variants), which keeps matches short:

```rust
match db.retrieve_document("library", "books/none.xml").await {
    Ok(bytes) => { /* ... */ }
    Err(e) if e.code() == Some("urdr:RES0001") => { /* not found */ }
    Err(e) => return Err(e),
}
```

Printed with `{}`, a server error reads `urdr:RES0001: document
"books/none.xml" not found`.

The codes a program meets most often:

| Code | Means | What to do |
| --- | --- | --- |
| `urdr:AUTH0001` | Wrong user name or password, or an expired token. | Check the credentials. Do not retry in a loop: the server slows down repeated failed logins. |
| `urdr:PERM0001` | Logged in, but not allowed. | Grant the program's user the right it needs. |
| `urdr:RES0001` | Not found: database, collection, document, user... | Usually a 404 for your users. |
| `urdr:RES0002` | Already exists. | Pick another name, or ignore it when you only wanted to make sure it exists. |
| `urdr:RES0004` | Someone saved the document after you read it; nothing was stored. | Reload and merge, or ask the user. |
| `urdr:DOC0001` | Not well-formed XML. | Show the message: it says where the parser stopped. |
| `urdr:TXN0001` | Write conflict; nothing was saved. | Run the whole transaction or update again. |
| `urdr:TXN0003` | The transaction is over (committed, rolled back, or idle for 5 minutes). | Begin a new one. |
| `urdr:TIME0001` | Over the time limit. | Make the query cheaper, or raise `timeout_ms`. |
| `urdr:CANC0001` | Cancelled. `QueryStream::cancel` reads it for you. | Nothing; you asked for it. |
| `urdr:LIMT0001` | The query held more in memory than the server allows (2 GiB by default). | Make the query hold less at once. |
| `urdr:LIMT0005` | The server is busy: the queries running at the same time hold all the memory it lets queries hold together. Nothing was changed. `is_server_busy()` tells it apart. | Send the same request again a little later. |
| `urdr:LIMT0002` | The result is bigger than the server sends (256 MiB by default), or function calls were nested too deeply; the message says which. | Return less, or page through it. Check that a recursive function ends. |
| `err:XPST0003` | The query is not valid XQuery. | Fix the query; `span` points at the place. |
| `err:XPDY0002` | A path has nothing to start from, or an external variable was not passed. | Pass `.context(...)`, or the variable. |
| `err:FODC0002` | `doc()` or `collection()` found nothing there (or you may not read it). | Check the name: database first, `"library/books/catalog.xml"`. |
| `err:SENR0001` | An item cannot be written out with this output method, such as an attribute on its own. | Ask for its value with `string()`. |

The full list, with every code Urdr uses, is on
[Error codes](../errors.md).

### Turning errors into HTTP answers

In a web service, map the codes your users can cause to proper HTTP
statuses, and treat everything else as a server error:

```rust
fn http_status(e: &ClientError) -> u16 {
    match e {
        ClientError::Server(s) => match s.code.as_str() {
            "urdr:RES0001" | "err:FODC0002" => 404,
            "urdr:RES0002" | "urdr:RES0004" | "urdr:TXN0001" => 409,
            "urdr:PERM0001" => 403,
            "urdr:DOC0001" => 400,
            "urdr:TIME0001" => 504,
            _ => 500,
        },
        _ => 503, // the database is unreachable
    }
}
```

## Connecting fails

`Client::connect` returns an error when it cannot get a logged-in
connection:

| What you see | Why | Fix |
| --- | --- | --- |
| `Io("cannot connect to localhost:7999: Connection refused ...")` | Nothing listens there: the server is down, or a wrong host or port. | Start the server; check the address. |
| `Io("no answer within 30 s")` | Something accepted the connection but never answered, or a firewall drops it silently. | Check the address and port, and that it is Urdr's port. |
| `Tls("invalid peer certificate: UnknownIssuer")` | The certificate is self-signed and not trusted. | Pass the server's `server.crt` as `ca_pem`. |
| `Tls("... certificate not valid for name ...")` | You connected by a name that is not on the certificate. | Set `server_name`, or make the certificate with that name ([Connecting](connecting.md#the-name-on-the-certificate)). |
| `Server` with `urdr:AUTH0001`, `fatal: true` | Wrong user name or password. | Check them. |
| `Auth("this server does not take login tokens ...")` | The server is older than login tokens. | Log in with the password, or update the server. |
| `Config("bad CA certificate: ...")` or `Config("the CA file holds no certificate")` | `ca_pem` is not a PEM certificate. | Pass the file's bytes as they are. |

## Retrying write conflicts

A write conflict (`urdr:TXN0001`) means another writer got there
first, and nothing of yours was saved, so trying the same work again is
safe. Retry a few times with a short, growing pause:

```rust
use std::time::Duration;
use urdr_client::{Client, ClientError, Query};

async fn add_note(db: &mut Client) -> Result<(), ClientError> {
    let mut tx = db.begin("library").await?;
    let step = tx
        .query(&Query::new("insert node <note/> into doc('library/books/catalog.xml')/*"))
        .await;
    match step {
        Ok(_) => tx.commit().await,
        Err(e) => {
            let _ = tx.rollback().await; // after a conflict it is already rolled back
            Err(e)
        }
    }
}

let mut attempt = 1;
loop {
    match add_note(&mut db).await {
        Err(e) if e.code() == Some("urdr:TXN0001") && attempt < 5 => {
            tokio::time::sleep(Duration::from_millis(20 << attempt)).await;
            attempt += 1;
        }
        other => break other?,
    }
}
```

Retry the *whole* unit of work, from reading onwards: the data you read
before may be what changed. Do not retry a version conflict
(`urdr:RES0004`) the same way: there the user's edit was based on an
old copy, and somebody has to decide how to merge it.

## Reconnecting

The client does not reconnect by itself, because only your program
knows whether the work in flight can be repeated. When the connection
is lost:

- the call that was waiting fails with `ClientError::Closed` or
  `ClientError::Io`, and so does every later call;
- an open transaction is rolled back on the server.

A small wrapper keeps one live connection and opens a new one when the
old one is gone:

```rust
use urdr_client::{Client, ClientError, ConnectOptions};

struct Database {
    options: ConnectOptions,
    client: Option<Client>,
}

impl Database {
    /// The current connection, opening one if there is none.
    async fn get(&mut self) -> Result<&mut Client, ClientError> {
        if self.client.is_none() {
            self.client = Some(Client::connect(&self.options).await?);
        }
        Ok(self.client.as_mut().expect("connected above"))
    }

    /// Runs `work`, and once more on a fresh connection if the old one was gone.
    async fn run<T>(
        &mut self,
        mut work: impl AsyncFnMut(&mut Client) -> Result<T, ClientError>,
    ) -> Result<T, ClientError> {
        match work(self.get().await?).await {
            Err(e) if connection_lost(&e) => {
                self.client = None;
                work(self.get().await?).await
            }
            other => other,
        }
    }
}

/// Errors after which the connection cannot be used again.
fn connection_lost(e: &ClientError) -> bool {
    match e {
        ClientError::Closed | ClientError::Io(_) | ClientError::Protocol(_) => true,
        ClientError::Server(s) => s.fatal,
        _ => false,
    }
}

let mut database = Database { options, client: None };
let titles = database
    .run(async |db| db.query(&Query::new(r#"collection("library")//title/string()"#)).await)
    .await?;
```

Use `run` for reads and for work that is safe to do twice. For a store
or update whose answer was lost with the connection, you cannot know
whether it was saved: check (fetch the document, compare its version)
before repeating it, or design the change so that doing it twice gives
the same result, as storing the same content again does.

## Features the server does not have yet

When the client is newer than the server, calls for features the server
lacks fail before anything is sent, with `ClientError::Config` such as
`the server speaks protocol 1.0, which cannot run stylesheets; it needs
1.1`. Update the server, or check first: `db.welcome().version` is the
protocol version agreed on (transactions need 1.2), and
`db.welcome().languages` contains `"XQUF30"` when update queries are
available.
