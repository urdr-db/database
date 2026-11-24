# Example: a catalog web service

This page puts the rest of this part of the guide together in one small
program: a Node.js web service that keeps a book catalog in Urdr. It
uses only Node.js's own `http` module and `@urdr/client`, so you can
run it as it is, and then move the same calls into Express, Fastify or
whatever framework you use.

It offers three addresses:

| Request | Answer |
| --- | --- |
| `GET /api/books?author=jane` | The matching books as JSON, shaped by the query. |
| `GET /books/b1` | One book as a web page, rendered by a stored XSLT stylesheet. |
| `POST /api/books/b2/price` with `{"price": "9.99"}` | Changes one price in the stored catalog. |

And it shows the habits worth keeping in any application:

- **one connection** for the whole program, opened at start and
  reopened if it is lost;
- **user input only as variables**, never pasted into query text;
- **a time limit** on every read, and **cancelling** the query when the
  visitor goes away;
- **error codes mapped to HTTP statuses**;
- **closing** the connection when the program stops.

## Before you start

You need a running server ([Getting started](../getting-started.md)),
the `library` database with `books/catalog.xml` from
[Your first database](../first-database.md), and the stylesheet
`xsl/book.xsl` from [Transforming with XSLT](xslt.md#a-stylesheet-to-work-with).
Then, as `admin`, make a user for the application that may read and
write `library` and nothing else:

```ts
await db.createUser("catalog-app", "a long random password");
await db.grant({ user: "catalog-app" }, { privilege: "write", database: "library" });
```

Set up a project:

```sh
mkdir catalog-app && cd catalog-app
npm init -y && npm pkg set type=module
npm install @urdr/client
npm install --save-dev typescript @types/node
```

## The program

Save this as `catalog-app.ts`:

```ts
// catalog-app.ts: a small web service over the library database.
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { readFileSync } from "node:fs";
import { connect, ConnectionClosedError, UrdrError, type Client } from "@urdr/client";

// --- Settings, from the environment -----------------------------------
const options = {
  host: process.env.URDR_HOST ?? "localhost",
  port: Number(process.env.URDR_PORT ?? 7878),
  username: process.env.URDR_USER ?? "catalog-app",
  password: process.env.URDR_PASSWORD ?? "",
  // Only for a server with a self-signed certificate:
  ca: process.env.URDR_CA ? readFileSync(process.env.URDR_CA, "utf8") : undefined,
};
const CATALOG = { database: "library", path: "books/catalog.xml" };

// --- One shared connection, reopened when it is lost ------------------
let client: Promise<Client> | undefined;
function database(): Promise<Client> {
  client ??= connect(options).catch((e) => {
    client = undefined;
    throw e;
  });
  return client;
}
async function withDatabase<T>(work: (db: Client) => Promise<T>): Promise<T> {
  const db = await database();
  try {
    return await work(db);
  } catch (e) {
    if (!(e instanceof ConnectionClosedError)) throw e;
    if (client && (await client) === db) client = undefined;
    return work(await database()); // once more, on a new connection
  }
}

// --- The requests ------------------------------------------------------

/** GET /api/books?author=...: matching books as JSON. */
async function listBooks(url: URL, signal: AbortSignal) {
  const author = url.searchParams.get("author") ?? "";
  const books = await withDatabase((db) =>
    db.queryJson(
      `declare variable $author as xs:string external;
       for $b in //book[$author = "" or contains(lower-case(author), lower-case($author))]
       order by $b/title
       return map {
         "id": string($b/@id),
         "title": string($b/title),
         "author": string($b/author),
         "year": xs:integer($b/@year),
         "price": string($b/price)
       }`,
      { context: CATALOG, variables: { author }, timeoutMs: 2_000, signal },
    ),
  );
  return { status: 200, type: "application/json", body: JSON.stringify(books) };
}

/** GET /books/ID: one book as a web page, rendered by a stored stylesheet. */
async function showBook(id: string, signal: AbortSignal) {
  const [page] = await withDatabase((db) =>
    db.transform(
      { database: "library", path: "xsl/book.xsl" },
      { source: CATALOG, parameters: { id }, timeoutMs: 2_000, signal },
    ),
  );
  return { status: 200, type: page!.mediaType, body: page!.text() };
}

/** POST /api/books/ID/price with {"price": "8.50"}: changes one price. */
async function setPrice(id: string, request: IncomingMessage) {
  const { price } = JSON.parse(await readBody(request)) as { price?: string };
  if (!price || !/^\d+(\.\d{1,2})?$/.test(price)) {
    return { status: 400, type: "text/plain", body: "price must look like 12.50" };
  }
  const result = await withDatabase((db) =>
    db.query(
      `declare variable $id external;
       declare variable $price external;
       for $p in doc("library/books/catalog.xml")//book[@id = $id]/price
       return replace value of node $p with $price`,
      { variables: { id, price } },
    ),
  );
  return result.documentsChanged === 0
    ? { status: 404, type: "text/plain", body: "no such book" }
    : { status: 204, type: "text/plain", body: "" };
}

// --- HTTP plumbing -----------------------------------------------------

function readBody(request: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk: string) => (body += chunk));
    request.on("end", () => resolve(body));
    request.on("error", reject);
  });
}

function status(e: unknown): number {
  if (!(e instanceof UrdrError)) return 503;
  switch (e.code) {
    case "err:XTMM9000": // the stylesheet's "no book" message
    case "urdr:RES0001":
      return 404;
    case "urdr:TXN0001":
      return 409;
    case "urdr:TIME0001":
      return 504;
    default:
      return 500;
  }
}

async function handle(request: IncomingMessage, response: ServerResponse) {
  // Stop the query on the server if the visitor goes away.
  const visitor = new AbortController();
  response.on("close", () => visitor.abort());

  const url = new URL(request.url ?? "/", "http://localhost");
  let page;
  try {
    let m;
    if (request.method === "GET" && url.pathname === "/api/books") {
      page = await listBooks(url, visitor.signal);
    } else if (request.method === "GET" && (m = /^\/books\/(\w+)$/.exec(url.pathname))) {
      page = await showBook(m[1]!, visitor.signal);
    } else if (request.method === "POST" && (m = /^\/api\/books\/(\w+)\/price$/.exec(url.pathname))) {
      page = await setPrice(m[1]!, request);
    } else {
      page = { status: 404, type: "text/plain", body: "not found" };
    }
  } catch (e) {
    if (visitor.signal.aborted) return; // nobody is listening any more
    console.error(e);
    page = { status: status(e), type: "text/plain", body: "sorry, that did not work" };
  }
  response.writeHead(page.status, { "content-type": page.type }).end(page.body);
}

const server = createServer((request, response) => void handle(request, response));
await database(); // fail at start, not on the first visitor, if Urdr cannot be reached
server.listen(8080, () => console.log("http://localhost:8080"));

// Close the connection when the program is told to stop.
process.on("SIGTERM", () => {
  server.close();
  void client?.then((db) => db.close());
});
```

## Running it

```sh
npx tsc --target es2022 --module nodenext --strict catalog-app.ts
URDR_PASSWORD='a long random password' URDR_CA=../urdr-data/tls/server.crt node catalog-app.js
```

In another terminal:

```sh
$ curl 'localhost:8080/api/books?author=jane'
[{"id":"b2","title":"Pride and Prejudice","author":"Jane Austen","year":1813,"price":"9.99"}]

$ curl localhost:8080/books/b1
<!DOCTYPE html>
<html>
  <head>
    <meta http-equiv="Content-Type" content="text/html; charset=UTF-8">
    <title>Moby-Dick</title>
  ...

$ curl -i -X POST -d '{"price":"8.50"}' localhost:8080/api/books/b2/price
HTTP/1.1 204 No Content

$ curl -i localhost:8080/books/zz
HTTP/1.1 404 Not Found
```

## What each part does

**The connection.** `database()` opens one connection the first time
it is needed and hands the same one to every request after that: one
connection carries many requests at once
([Connecting](connecting.md#one-connection-many-requests-at-once)).
`withDatabase` runs a step, and if the connection turned out to be
gone (the server restarted), opens a new one and runs it once more.
That is safe here because the reads can run twice, and setting a price
twice to the same value gives the same result. For changes that are
not like that, see [Reconnecting](errors.md#reconnecting).

The program calls `database()` once before it starts listening, so a
wrong password or certificate shows up at start, not when the first
visitor arrives.

**The search.** The author typed by the visitor goes in as the external
variable `$author`, so whatever they type is only ever compared as
text. The query builds exactly the objects the API returns with
`map { ... }`, so the service passes them on without reshaping. The
price stays a string, so `"8.50"` keeps its trailing zero and no cents
are lost to binary fractions ([Numbers in JSON](results.md#numbers-in-json)).

**The page.** The stylesheet does the rendering on the server, and
`page.mediaType` becomes the `Content-Type`. When there is no such book,
the stylesheet stops with `xsl:message terminate="yes"`, which arrives
as `err:XTMM9000`, and `status()` turns it into a 404.

**The change.** An XQuery Update query changes the one price in place;
the rest of the document never travels. `documentsChanged` tells
whether a book matched. The price is checked in TypeScript first, so
only well-formed values reach the data. A write conflict with another
writer (`urdr:TXN0001`) becomes a 409, and the caller may simply try
again.

**Time limits and cancelling.** Each read has `timeoutMs: 2_000`, and
gets the `AbortSignal` of the visitor's request: when they close the
tab, the query stops on the server instead of finishing for nobody.

**Stopping.** On `SIGTERM` (what Docker, systemd and most hosts send),
the program stops taking requests and says goodbye to the server.

## Where to go from here

- Several steps that must be saved together:
  [Transactions](documents.md#transactions-several-steps-saved-together).
- Editing whole documents in a form, without overwriting someone else's
  save: [Saving safely](documents.md#saving-safely-when-several-people-edit).
- Fast lookups in large collections: [Indexes](../indexes.md) and
  [Searching collections](../collections.md).
- Searching text by words rather than exact matches:
  [Full-text search](../full-text.md).
- Running the server for real users: [Running a server in production](../production.md).
