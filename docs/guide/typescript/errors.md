# Errors and lost connections

Things go wrong in three different ways, and an application should
treat them differently:

1. **The server said no** to one request: a query has a typo, a
   document is missing, a save came too late. The connection is fine;
   only that request failed. These are `UrdrError`s with a code.
2. **The connection broke**: the server restarted, the network dropped,
   or you closed it. Every request still waiting fails, and so does
   every later call. These are `ConnectionClosedError`s, or the network
   error itself.
3. **The client refused** before sending anything, because the server
   is too old for a feature. These are plain `Error`s whose message says
   which protocol version is needed.

## The server's errors: `UrdrError`

```ts
import { UrdrError } from "@urdr/client";

try {
  await db.queryJson("//book[", { context: library });
} catch (e) {
  if (e instanceof UrdrError) {
    e.code;      // "err:XPST0003"
    e.message;   // "err:XPST0003: expected an expression, found end of query"
    e.span;      // { startLine: 1, startColumn: 8, endLine: 1, endColumn: 8, moduleUri: "" }
    e.fatal;     // false: the connection is still usable
  }
}
```

| Field | What it is |
| --- | --- |
| `code` | The error's short name with its prefix. `err:` codes are the W3C's own, the same in every XQuery and XSLT processor; `urdr:` codes are Urdr's. |
| `message` | The code and a sentence saying what went wrong. Fine to log; think twice before showing it to the public, as it can contain parts of your query. |
| `span` | For query errors, where in the query it happened (lines and columns from 1). `undefined` otherwise. |
| `fatal` | `true` if the server closed the connection after this error, such as a failed login. Almost always `false`. |
| `localName`, `prefix`, `namespaceUri` | The code in pieces, if you need them. |
| `isVersionConflict` | `true` for `urdr:RES0004`: a [safe save](documents.md#saving-safely-when-several-people-edit) came too late. |
| `isWriteConflict` | `true` for `urdr:TXN0001`: another transaction changed the same document first. |
| `isServerBusy` | `true` for `urdr:LIMT0005`: the server was busy, nothing was changed, and sending the same request again later may succeed. |

The codes an application meets most often:

| Code | Means | What to do |
| --- | --- | --- |
| `urdr:AUTH0001` | Wrong user name or password, or an expired token. | Check the credentials. Do not retry in a loop: the server slows down repeated failed logins. |
| `urdr:PERM0001` | Logged in, but not allowed. | Grant the application's user the right it needs. |
| `urdr:RES0001` | Not found: database, collection, document, user... | Usually a 404 for your users. |
| `urdr:RES0002` | Already exists. | Pick another name, or ignore it when you only wanted to make sure it exists. |
| `urdr:RES0004` | Someone saved the document after you read it; nothing was stored. | Reload and merge, or ask the user. |
| `urdr:DOC0001` | Not well-formed XML. | Show the message: it says where the parser stopped. |
| `urdr:TXN0001` | Write conflict; nothing was saved. | Run the whole transaction or update again. |
| `urdr:TXN0003` | The transaction is over (committed, rolled back, or idle for 5 minutes). | Begin a new one. |
| `urdr:TIME0001` | Over the time limit. | Make the query cheaper, or raise `timeoutMs`. |
| `urdr:CANC0001` | Cancelled by your `AbortSignal`. | Nothing; you asked for it. |
| `urdr:LIMT0002` | The result is bigger than the server sends (256 MiB by default), or function calls were nested too deeply; the message says which. | Return less, or page through it. Check that a recursive function ends. |
| `urdr:LIMT0003` | Too many requests running on this connection (64 by default). Nothing was done. | Wait for some to finish, then send again. |
| `urdr:LIMT0005` | The server is busy: the queries running at the same time hold all the memory it lets queries hold together. Nothing was changed. `isServerBusy` tells it apart. | Send the same request again a little later. |
| `err:XPST0003` | The query is not valid XQuery. | Fix the query; `span` points at the place. |
| `err:XPDY0002` | A path has nothing to start from, or an external variable was not passed. | Pass `context`, or the variable. |
| `err:FODC0002` | `doc()` or `collection()` found nothing there (or you may not read it). | Check the name: database first, `"library/books/catalog.xml"`. |

The full list, with every code Urdr uses, is on
[Error codes](../errors.md).

### Turning errors into HTTP answers

In a web backend, map the codes your users can cause to proper HTTP
statuses, and treat everything else as a server error:

```ts
function httpStatus(e: unknown): number {
  if (!(e instanceof UrdrError)) return 503; // the database is unreachable
  switch (e.code) {
    case "urdr:RES0001": case "err:FODC0002": return 404;
    case "urdr:RES0002": case "urdr:RES0004": case "urdr:TXN0001": return 409;
    case "urdr:PERM0001": return 403;
    case "urdr:DOC0001": return 400;
    case "urdr:TIME0001": return 504;
    default: return 500;
  }
}
```

## Connecting fails

`connect` rejects when it cannot get a logged-in connection:

| What you see | Why | Fix |
| --- | --- | --- |
| `Error` with `code` `ECONNREFUSED` | Nothing listens there: the server is down, or a wrong host or port. | Start the server; check `host` and `port`. |
| `Error` with `code` `DEPTH_ZERO_SELF_SIGNED_CERT` or `SELF_SIGNED_CERT_IN_CHAIN` | The certificate is self-signed and not trusted. | Pass the server's `server.crt` as `ca`. |
| `Error` "Hostname/IP does not match certificate's altnames" | You connected by a name that is not on the certificate. | Set `servername`, or make the certificate with that name ([Connecting](connecting.md#the-name-on-the-certificate)). |
| `UrdrError` `urdr:AUTH0001`, `fatal: true` | Wrong user name or password. | Check them. |
| `Error` "the server does not take login tokens" | The server is older than login tokens. | Log in with the password, or update the server. |

## Retrying write conflicts

A write conflict (`urdr:TXN0001`) means another writer got there
first, and nothing of yours was saved, so trying the same work again is
safe. Retry a few times with a short, growing pause:

```ts
async function withRetry<T>(work: () => Promise<T>, attempts = 5): Promise<T> {
  for (let i = 1; ; i++) {
    try {
      return await work();
    } catch (e) {
      if (!(e instanceof UrdrError && e.isWriteConflict) || i === attempts) throw e;
      await new Promise((r) => setTimeout(r, 20 * 2 ** i * Math.random()));
    }
  }
}

await withRetry(async () => {
  const tx = await db.begin("library");
  try {
    await tx.query(/* ... */ "insert node <note/> into doc('library/books/catalog.xml')/*");
    await tx.commit();
  } catch (e) {
    await tx.rollback().catch(() => {}); // after a conflict it is already rolled back
    throw e;
  }
});
```

Retry the *whole* unit of work, from reading onwards: the data you read
before may be what changed. Do not retry a version conflict
(`urdr:RES0004`) the same way: there the user's edit was based on an
old copy, and somebody has to decide how to merge it.

## Reconnecting

The client does not reconnect by itself, because only your application
knows whether the work in flight can be repeated. When the connection
is lost:

- every request still waiting rejects with a `ConnectionClosedError`
  (or the network error that ended it);
- every later call throws `ConnectionClosedError` at once;
- an open transaction is rolled back on the server.

A small wrapper keeps one live connection and opens a new one when the
old one is gone:

```ts
import { connect, ConnectionClosedError, type Client, type ConnectOptions } from "@urdr/client";

class Database {
  private client: Promise<Client> | undefined;
  constructor(private readonly options: ConnectOptions) {}

  /** The current connection, opening one if there is none. */
  get(): Promise<Client> {
    this.client ??= connect(this.options).catch((e) => {
      this.client = undefined; // try again next time
      throw e;
    });
    return this.client;
  }

  /** Runs `work`, and once more on a fresh connection if the old one was gone. */
  async run<T>(work: (db: Client) => Promise<T>): Promise<T> {
    const db = await this.get();
    try {
      return await work(db);
    } catch (e) {
      if (!(e instanceof ConnectionClosedError) && (e as NodeJS.ErrnoException).code !== "ECONNRESET") throw e;
      if (this.client && (await this.client) === db) this.client = undefined;
      return work(await this.get());
    }
  }

  close(): void {
    void this.client?.then((db) => db.close());
    this.client = undefined;
  }
}

const database = new Database({ host: "localhost", username: "catalog-app", password, ca });
const titles = await database.run((db) => db.queryJson('collection("library")//title/string()'));
```

Use `run` for reads and for work that is safe to do twice. For a store
or update whose answer was lost with the connection, you cannot know
whether it was saved: check (fetch the document, compare its version)
before repeating it, or design the change so that doing it twice gives
the same result, as `storeDocument` with the same content does.

## Features the server does not have yet

When the client is newer than the server, calls for features the server
lacks reject before anything is sent, with a plain `Error` such as
`the server speaks protocol 1.0, which cannot run stylesheets; it needs
1.1`. Update the server, or check first: `db.welcome.version` is the
protocol version agreed on, and `db.supportsUpdates` says whether update
queries and transactions are available.
