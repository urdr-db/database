# Connecting from TypeScript

This part of the guide is for people who build an application, such as
a website backend, a script or a desktop tool, that keeps its XML in
Urdr and talks to it from TypeScript or JavaScript. It uses
`@urdr/client`, Urdr's official TypeScript client.

Think of the client as a telephone line to the database. You dial once
(`connect`), say who you are (the login), and then ask as many
questions as you like over the same line until you hang up (`close`).
Opening the line is the slow part; asking a question is quick. So an
application opens one connection when it starts and keeps it.

The pages in this part:

1. **Connecting** (this page): installing, certificates, logging in and
   every connection setting.
2. [Running queries](queries.md): XQuery and XPath, user input as
   variables, time limits, streaming and cancelling.
3. [Results and output formats](results.md): what a result item is,
   XML, JSON, text and HTML output, and serialization parameters.
4. [Transforming with XSLT](xslt.md): running stylesheets on the
   server and getting back every file they write.
5. [Storing and fetching documents](documents.md): databases,
   collections, documents, safe saving, transactions and imports.
6. [Errors and lost connections](errors.md): error codes, which errors
   are worth retrying, and reconnecting.
7. [Example: a catalog web service](example-app.md): all of it together
   in one small Node.js program.
8. [Client reference](reference.md): every method, in one table.

The examples use the `library` database of
[Your first database](../first-database.md): a collection `books` with
the document `books/catalog.xml`.

## Install

The client needs Node.js 20 or newer (22 or newer to use WebSocket from
Node.js), and is written in TypeScript, so its types come with it.

```sh
npm install @urdr/client
```

That installs the newest finished release. To choose another version, name
it after an `@`:

| You want | Command |
| --- | --- |
| The newest release | `npm install @urdr/client` |
| One exact version, for example to match your server | `npm install @urdr/client@0.7.1` |
| The newest pre-release, to try what comes next | `npm install @urdr/client@alpha` |

A **pre-release** has a hyphen in its version, such as `0.7.2-alpha.1`. It
is an early build for trying things out. npm never picks one unless you ask
for it, so a plain install stays on finished releases.

Since 0.7.2-alpha.1, a release that carries the client reaches npm within
minutes of its publication on GitHub. Of the versions before that, npm has
only 0.4.0 and 0.7.1.

A release that carries the client also has the package as a file,
`urdr-client-VERSION.tgz`, among its downloads on
[GitHub](https://github.com/urdr-db/database/releases). It is the same file
npm gets. Use it on a machine that cannot reach npm:
`npm install ./urdr-client-0.7.1.tgz`.

The package is an ES module, so your project needs `"type": "module"` in
`package.json` or `.mts` files.

The client's version should be the server's or older. A newer server
understands every older client; an older server may lack features a new
client offers, and the client then refuses that call with a plain
`Error` that names the protocol version it needs, rather than sending
something the server would misread.

## The shortest program

```ts
import { readFileSync } from "node:fs";
import { connect } from "@urdr/client";

const db = await connect({
  host: "localhost",
  port: 7878,
  username: "admin",
  password: process.env.URDR_PASSWORD!,
  ca: readFileSync("urdr-data/tls/server.crt", "utf8"),
});

console.log(await db.queryJson("1 + 1")); // [2]
db.close();
```

`connect` resolves once the connection is open and the login has
succeeded, so if it resolves, you are in. If the server cannot be
reached, the certificate is not trusted or the password is wrong, it
rejects (see [Errors and lost connections](errors.md)).

## Certificates: why `ca` is there

Urdr only speaks encrypted connections (TLS, the same encryption as
`https` in a browser). Encryption alone is not enough: the client also
has to be sure it is talking to *your* server and not to someone in
between. It checks that with the server's **certificate**, a small file
that says "I am `localhost`" (or `db.example.org`) and is signed by
someone the client trusts.

There are two cases:

- **A certificate from a public authority**, such as Let's Encrypt or
  your university's IT (see
  [Running a server in production](../production.md)). Node.js trusts
  these already. Leave `ca` out.
- **A self-signed certificate**, which `urdr init --self-signed` makes
  for development. Nobody vouches for it, so Node.js refuses it until you
  tell the client to trust that one file: pass the server's
  `urdr-data/tls/server.crt` as `ca`. With Docker, copy it out first:
  `docker cp urdr:/data/tls/server.crt .`

`ca` takes the PEM text, a `Buffer`, or an array of them (to trust
several). Passing `ca` trusts *only* what you pass, not the system's
list as well, so use it for self-signed servers only.

Never turn checking off (for example with
`NODE_TLS_REJECT_UNAUTHORIZED=0`). The login is designed so that the
password is never sent, but an unchecked connection still lets someone
in between read every query and result.

### The name on the certificate

The client checks that the certificate's name matches the host you
connected to. `urdr init --self-signed --hostname localhost` makes a
certificate for `localhost`. If you connect by another name, such as an
IP address or a Docker service name, the check fails with an error like
`Hostname/IP does not match certificate's altnames`. Either make the
certificate with that name (`--hostname urdr`), or tell the client which
name to expect:

```ts
const db = await connect({
  host: "127.0.0.1",          // where to connect
  servername: "localhost",    // the name on the certificate
  username: "admin",
  password,
  ca,
});
```

## Logging in

The client logs in with a method called SCRAM (Salted Challenge
Response). In plain words: the server asks a question that only someone
who knows the password can answer, and the client answers it. **The
password itself never travels**, not even encrypted. The client also
checks the server's own answer, so a fake server that does not know
your stored password cannot pretend the login worked.

Over Node.js's TLS connection the login is also tied to that exact
connection (SCRAM-SHA-256-PLUS, "channel binding"), so an attacker who
somehow got hold of a trusted certificate still cannot pass your login
on to the real server.

After `connect`, `db.user` is the name you are logged in as and
`db.sessionId` the server's id for this connection, which also appears
in the server's log.

### Which user should the application log in as?

Do not use `admin` in an application. Create a user for it with only
the rights it needs, so a bug in the application cannot drop
databases. As `admin`, once:

```ts
await db.createUser("catalog-app", "a long random password");
await db.grant({ user: "catalog-app" }, { privilege: "write", database: "library" });
```

`read` lets a user query and fetch, `write` adds storing and changing,
and `manage` adds creating and dropping collections and indexes. See
[Users, security and limits](../security.md). Passwords need at least 8
characters. Keep the password out of your code: read it from an
environment variable or your platform's secret store.

An application with its own users (people logging in to your website)
usually connects with **one** Urdr user of its own and checks its users
itself. Give each person their own Urdr user only if Urdr's own
permissions should decide what each one sees; then each person needs
their own connection.

### Login tokens

A login token is a temporary password the server makes for you. It is
handy when one part of a system knows the password and another part
should only be able to log in for a while, such as a browser tab.

```ts
const { token, expiresInSeconds } = await db.createToken(); // valid for an hour
const again = await connect({ host, username: "admin", password: "", token, ca });
// ...
await again.revokeToken(token); // ends it early, for example on log-out
```

With `token` set, `password` is not used (it is still required by the
type, so pass `""`). A token is also accepted by the HTTP API as a
bearer token. Keep it as secret as the password. A token login has no
server proof of its own, so it relies entirely on the certificate check
above.

## Every connection setting

`connect(options)` takes:

| Option | Default | What it does |
| --- | --- | --- |
| `host` | `"localhost"` | The server's host name or IP address. |
| `port` | `7878` | The server's port (`DEFAULT_PORT`). |
| `username` | (required) | The Urdr user to log in as. |
| `password` | (required) | Their password. Ignored when `token` is set. |
| `token` | none | A login token from `createToken()` or the HTTP API, used instead of the password. Needs a server with protocol 1.9 or later. |
| `ca` | the system's trusted authorities | Certificates to trust instead, as PEM text, a `Buffer` or an array. For self-signed servers. |
| `servername` | `host` | The name the certificate must carry. |
| `maxFrameSize` | 16 MiB | The largest single message the client accepts from the server. Results and documents larger than this still work: they arrive in pieces. Lower it only to cap memory on a small device. |
| `connectTimeoutMs` | 30000 (30 s) | Time limit for connecting and logging in, in milliseconds. Past it `connect` drops the connection and rejects with `ConnectTimeoutError`. `0` waits without limit. |

A server that accepts the connection but never answers, or a network
that drops it silently, makes `connect` give up after `connectTimeoutMs`
with `ConnectTimeoutError` ("no answer from db.example.org:7878 within
30 s"), as the Rust client does. A server that is down answers at once
with `ECONNREFUSED`. `connectWebSocket` takes the same option.

## One connection, many requests at once

One connection can carry many requests at the same time: each request
gets its own number, and answers come back tagged with it. You do not
need a connection pool for parallel work.

```ts
const [titles, count] = await Promise.all([
  db.queryJson('doc("library/books/catalog.xml")//title/string()'),
  db.queryJson('count(collection("library"))'),
]);
```

The server lets one connection have 64 requests running by default
(`--max-requests-per-connection`); one more fails at once with
`urdr:LIMT0003`, which changes nothing and can be sent again. It also
runs only so many queries at once for everybody (4 per processor core);
the rest wait their turn, and the wait counts against their time limit.
So a pool of a few connections helps only when one application really
runs many slow queries at once, or when different users need their own
logins.

## Closing

`db.close()` says goodbye and closes the connection. Requests still
running are cancelled and their promises reject with a
`ConnectionClosedError`, and an open transaction is rolled back. Close
the connection when your program ends, for example on `SIGTERM`, so the
server is not left waiting:

```ts
process.on("SIGTERM", () => {
  db.close();
  process.exit(0);
});
```

A connection can also end without you closing it: the server restarts,
the network drops, or the server was told to stop. Then every pending
request rejects, and further calls throw. The client does **not**
reconnect by itself; [Errors and lost connections](errors.md#reconnecting)
shows a small wrapper that does.

## From a browser

A browser cannot open the kind of connection `connect` uses, so the
same protocol also runs over a WebSocket on the same port.

```ts
import { connectWebSocket } from "@urdr/client";

const db = await connectWebSocket({ url: "wss://db.example.org:7878", username, password });
```

Bundlers such as Vite, webpack or esbuild pick the browser build of the
package by themselves (or import `@urdr/client/browser`); it uses no
Node.js modules. The `Client` you get back is the same, with every
method on these pages.

`connectWebSocket` takes `url` (a URL without a path gets
`/ratatoskr`, the server's WebSocket endpoint), `username`, `password`
or `token`, and `maxFrameSize`. There is no `ca`: the browser checks the
certificate itself, so a self-signed server has to be trusted by the
browser first (open `https://localhost:7878` once and accept it, or
install the certificate); in Node.js, start it with
`NODE_EXTRA_CA_CERTS=urdr-data/tls/server.crt`. The login works the same way, but a browser
cannot tie it to the connection, so it is plain SCRAM-SHA-256 without
channel binding.

Two warnings for browser apps:

- A password in browser code is visible to every visitor. Let people
  type their own Urdr password, or have your backend make a login token
  for them with `createToken()` and hand only the token to the page.
- The server must be reachable from the visitor's browser, which often
  means opening it to the internet. Usually a backend that holds the
  connection and offers only the requests your pages need is safer.

## Reference

- The client's own README: [`clients/typescript`](../../../clients/typescript/README.md).
- The protocol it speaks: [`spec/protocol`](../../../spec/protocol/README.md).
- Server settings named here: [Configuration reference](../configuration.md).
