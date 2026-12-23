# Connecting from Rust

This part of the guide is for people who build a program in Rust, such
as a command-line tool, a web service or a batch job, that keeps its
XML in Urdr and talks to it over the network. It uses `urdr-client`,
Urdr's own Rust client: the same crate the `urdr shell` command is
built on.

Think of the client as a telephone line to the database. You dial once
(`Client::connect`), say who you are (the login), and then ask as many
questions as you like over the same line until you hang up (`close`).
Opening the line is the slow part; asking a question is quick. So a
program opens one connection when it starts and keeps it.

The pages in this part:

1. **Connecting** (this page): adding the crate, certificates, logging
   in and every connection setting.
2. [Running queries](queries.md): XQuery and XPath, results and output
   formats, user input as variables, time limits, streaming and
   cancelling.
3. [Transforming with XSLT](xslt.md): running stylesheets on the
   server and getting back every file they write.
4. [Storing and fetching documents](documents.md): databases,
   collections, safe saving, transactions, imports and administration.
5. [Errors and lost connections](errors.md): `ClientError`, error
   codes, retrying conflicts and reconnecting.
6. [Example: a catalog tool](example-app.md): a small command-line
   program that puts it all together.
7. [Client reference](reference.md): every method, in one table.

The examples use the `library` database of
[Your first database](../first-database.md): a collection `books` with
the document `books/catalog.xml`. They were run against Urdr 0.4.0.

> **The API is not stable yet.** Until Urdr 1.0 the Rust client can
> change between releases without notice (architecture invariant 20).
> Pin the version you build against, and read the changelog before you
> move to a new one.

## Add the crate

`urdr-client` is not published on crates.io. Take it from the Urdr
repository instead, pinned to the release tag of your server (or an
older one):

```toml
[dependencies]
urdr-client = { git = "https://github.com/urdr-db/database", tag = "v0.4.0" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

With a checkout of the repository next to your project, a path works
too: `urdr-client = { path = "../database/crates/urdr-client" }`. The
crate needs Rust 1.95 or newer.

The client is `async` and runs on [Tokio](https://tokio.rs), the most
widely used async runtime for Rust: every call that talks to the server
returns a future you `.await`. `#[tokio::main]` on `main` sets the
runtime up. The client brings its own TLS (rustls), so it needs no
OpenSSL on the machine.

The client's version should be the server's or older. A newer server
understands every older client; an older server may lack features a new
client offers, and the client then refuses that call with
`ClientError::Config`, whose message names the protocol version it
needs, rather than sending something the server would misread.

## The shortest program

```rust
use urdr_client::{Client, ClientError, ConnectOptions, Query};

#[tokio::main]
async fn main() -> Result<(), ClientError> {
    let password = std::env::var("URDR_PASSWORD").expect("set URDR_PASSWORD");
    let mut db = Client::connect(&ConnectOptions {
        ca_pem: Some(std::fs::read("urdr-data/tls/server.crt")?),
        ..ConnectOptions::new("localhost:7878", "admin", &password)
    })
    .await?;

    let result = db.query(&Query::new("1 + 1")).await?;
    println!("{}", result.items[0].text()); // 2

    db.close().await
}
```

`Client::connect` returns once the connection is open and the login has
succeeded, so if it returns `Ok`, you are in. If the server cannot be
reached, the certificate is not trusted or the password is wrong, it
returns an error (see [Errors and lost connections](errors.md)).

`ConnectOptions::new(address, username, password)` fills in every other
setting with its default; the `..` syntax above changes only the ones
you name. The address is `host:port`, or just a host name for the
default port 7878 (`DEFAULT_PORT`). Write an IPv6 address in brackets
with its port: `[::1]:7878`.

## Certificates: why `ca_pem` is there

Urdr only speaks encrypted connections (TLS, the same encryption as
`https` in a browser). Encryption alone is not enough: the client also
has to be sure it is talking to *your* server and not to someone in
between. It checks that with the server's **certificate**, a small file
that says "I am `localhost`" (or `db.example.org`) and is signed by
someone the client trusts.

There are two cases:

- **A certificate from a public authority**, such as Let's Encrypt or
  your university's IT (see
  [Running a server in production](../production.md)). The client
  trusts the authorities your operating system trusts. Leave `ca_pem`
  as `None`.
- **A self-signed certificate**, which `urdr init --self-signed` makes
  for development. Nobody vouches for it, so the client refuses it
  (`ClientError::Tls("invalid peer certificate: UnknownIssuer")`) until
  you tell it to trust that one file: pass the bytes of the server's
  `urdr-data/tls/server.crt` as `ca_pem`. With Docker, copy it out
  first: `docker cp urdr:/data/tls/server.crt .`

`ca_pem` takes PEM text as bytes; a file with several certificates
trusts all of them. Passing `ca_pem` trusts *only* what you pass, not
the system's list as well, so use it for self-signed servers only.

The client offers no switch to turn the check off. An unchecked
connection would let someone in between read every query and result.

The client speaks TLS 1.3 only, as the server does.

### The name on the certificate

The client checks that the certificate's name matches the host you
connected to. `urdr init --self-signed --hostname localhost` makes a
certificate for `localhost`. If you connect by another name, such as an
IP address or a Docker service name, the check fails with an error like
`certificate not valid for name "127.0.0.1"`. Either make the
certificate with that name (`--hostname urdr`), or tell the client which
name to expect:

```rust
let db = Client::connect(&ConnectOptions {
    server_name: "localhost".into(), // the name on the certificate
    ca_pem: Some(ca),
    ..ConnectOptions::new("127.0.0.1:7878", "admin", &password) // where to connect
})
.await?;
```

## Logging in

The client logs in with a method called SCRAM (Salted Challenge
Response). In plain words: the server asks a question that only someone
who knows the password can answer, and the client answers it. **The
password itself never travels**, not even encrypted. The client also
checks the server's own answer, so a fake server that does not know
your stored password cannot pretend the login worked; if it fails that
check, `connect` returns `ClientError::Auth`.

The login is also tied to that exact TLS connection
(SCRAM-SHA-256-PLUS, "channel binding"), so an attacker who somehow got
hold of a trusted certificate still cannot pass your login on to the
real server.

A wrong user name or password comes back as `ClientError::Server` with
the code `urdr:AUTH0001`, and the server closes the connection.

After `connect`, `db.user()` is the name you are logged in as, and
`db.welcome()` what the server said about itself: its version
(`server_version`), the protocol version both sides agreed on
(`version`), the query languages it accepts (`languages`, where
`XQUF30` means it runs update queries) and its login methods.

### Which user should the program log in as?

Do not use `admin` in a program. Create a user for it with only the
rights it needs, so a bug cannot drop databases. As `admin`, once:

```rust
use urdr_client::{Grant, Holder, Privilege};

db.create_user("catalog-app", "a long random password").await?;
db.grant(
    &Holder::User("catalog-app".into()),
    &Grant::database(Privilege::Write, "library"),
)
.await?;
```

`Privilege::Read` lets a user query and fetch, `Write` adds storing and
changing, and `Manage` adds creating and dropping collections and
indexes. `Grant::collection` narrows a grant to one collection, and
`Grant::server` gives a server-wide right such as `CreateDatabase`. See
[Users, security and limits](../security.md). Passwords need at least 8
characters (`MIN_PASSWORD_LEN`); a shorter one fails with
`ClientError::Config` before anything is sent. As when logging in, the
new password is not sent: the client turns it into a SCRAM credential
and sends only that. Keep the password out of your code: read it from
an environment variable or your platform's secret store.

A program with its own users (people logging in to your website)
usually connects with **one** Urdr user of its own and checks its users
itself. Give each person their own Urdr user only if Urdr's own
permissions should decide what each one sees; then each person needs
their own connection.

### Login tokens

A login token is a temporary password the server makes for you. It is
handy when one part of a system knows the password and another part
should only be able to log in for a while, such as a browser page that
talks to the HTTP API.

```rust
let token = db.create_token().await?; // token.token, valid token.expires_in_seconds (3600)

let mut again = Client::connect(&ConnectOptions {
    token: Some(token.token.clone()),
    ca_pem: Some(ca),
    ..ConnectOptions::new("localhost", "admin", "")
})
.await?;
// ...
again.revoke_token(&token.token).await?; // ends it early, for example on log-out
```

With `token` set, the password is not used, so pass `""`. A token is
also accepted by the HTTP API as a bearer token. Keep it as secret as
the password. A token login has no server proof of its own, so it
relies entirely on the certificate check above.

## Every connection setting

`ConnectOptions` has these fields:

| Field | Default | What it does |
| --- | --- | --- |
| `address` | (required) | `host:port`, or a host name for port 7878. |
| `username` | (required) | The Urdr user to log in as. |
| `password` | (required) | Their password. Used for the SCRAM login only, never sent. Ignored when `token` is set. |
| `token` | `None` | A login token from `create_token()` or the HTTP API, used instead of the password. Needs a server with protocol 1.9 or later. |
| `ca_pem` | `None`: the system's trusted authorities | PEM certificates to trust instead, as bytes. For self-signed servers. |
| `server_name` | empty: the host of `address` | The name the certificate must carry. |
| `max_frame_size` | `0`: 16 MiB | The largest single message the client accepts from the server. Results and documents larger than this still work: they arrive in pieces. Lower it only to cap memory on a small device. |
| `client_name` | `"urdr-client"` | The name the client gives the server when connecting. |
| `timeout` | 30 seconds | How long the client waits for the server while connecting and logging in. Past it `connect` fails with `ClientError::Io`, whose message says "no answer within 30 s". It does not limit requests: see [How long a request may take](#how-long-a-request-may-take). |

### How long a request may take

A phone call is a good picture: `timeout` is how long you let it ring,
not how long the conversation may last. Once the client is logged in, it
waits for each answer as long as the server needs. A query, an import
that builds its indexes at the end or a backup of a big database may
leave the server silent for minutes, and that is not an error.

- To limit a query, set `Query::timeout_ms` (see
  [Running queries](queries.md#time-limits)). The server then stops the
  query and answers with `urdr:TIME0001`, and the connection stays
  usable. Without it the server's own limit applies, 5 minutes by
  default (`query_time` in [Configuration](../configuration.md)).
- A server that vanished without closing the connection (a machine
  switched off, a cable pulled) is noticed by *keep-alive probes*: small
  network packets that ask "are you still there?". The client sends the
  first after 60 seconds of silence and then one every 15 seconds, and
  the operating system gives the connection up after some unanswered
  ones (9 by default on Linux, so after a little over 3 minutes). The
  call then fails with `ClientError::Io`. These times are fixed.

The `urdr` command line (`urdr shell`, `urdr import` and the others) uses
this client, so the same holds there. The TypeScript client also limits
only connecting and logging in. In version 0.5.3 and before, the Rust
client and the command line gave up on **any** answer that took longer
than `timeout`: `urdr import` of 1 GB or `\backup` could report "no
answer within 30 s" although the server finished the work. With such a
version, raise `timeout` for slow requests.

## One request at a time

Every method that talks to the server takes `&mut self`: one connection
runs one request at a time, and the Rust compiler makes sure of it. A
`Transaction` or `QueryStream` borrows the client until you are done
with it, so their steps cannot mix with other requests by mistake.

For work in parallel, open several connections. The `Client` is `Send`,
so each can live in its own Tokio task, or you can keep a few in a pool.
For a web service where many handlers share one connection, wrap it in
a `tokio::sync::Mutex` and hold the lock for one request (or one
transaction) at a time:

```rust
use std::sync::Arc;
use tokio::sync::Mutex;

let db = Arc::new(Mutex::new(Client::connect(&options).await?));

// In a handler:
let titles = db.lock().await.query(&Query::new("//title/string()")).await?;
```

A shared connection queues the requests, which is fine for quick ones.
If some requests are slow, give them a connection of their own so they
do not hold up the rest. The server runs only so many queries at once
for everybody (4 per processor core by default); the rest wait their
turn, and the wait counts against their time limit.

## Closing

`db.close().await` says goodbye and closes the connection. It takes the
client by value, so it cannot be used afterwards. A transaction still
open on the server is rolled back. Close the connection when your
program ends, so the server is not left waiting. Dropping a `Client`
without `close` also ends the connection, just less politely: the
server notices the connection went away and rolls back the same way.

A connection can also end without you closing it: the server restarts,
the network drops, or the server was told to stop. Then calls fail with
`ClientError::Closed` or `ClientError::Io`. The client does **not**
reconnect by itself; [Errors and lost connections](errors.md#reconnecting)
shows how to do it.

## Not in the Rust client

- **WebSocket.** The TypeScript client can also connect over a
  WebSocket, for browsers. The Rust client speaks only the direct TLS
  connection, which every program outside a browser can open.
- **Several requests at once on one connection.** The protocol allows
  it, and the TypeScript client uses it; the Rust client runs one at a
  time, as above. Use more connections instead.

## Reference

- The crate's own documentation: `cargo doc -p urdr-client --open` in
  the Urdr repository, or the rustdoc in
  [`crates/urdr-client/src`](../../../crates/urdr-client/src/lib.rs).
- The protocol it speaks: [`spec/protocol`](../../../spec/protocol/README.md).
- Server settings named here: [Configuration reference](../configuration.md).
