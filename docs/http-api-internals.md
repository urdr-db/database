# Inside the HTTP API (`urdr-http-api`)

This page is for people changing the HTTP API. To use it, see
[`docs/http-api.md`](http-api.md).

`urdr-http-api` answers the routes under `/v1` on the server's TLS port.
It sits in layer 7 next to the server. Unlike the Ratatoskr connection
code, it calls `urdr_engine::Engine` directly rather than through the
server's `Backend` trait. That is the same engine the server uses, so a
user may do exactly the same things over HTTP as over the wire protocol
([internals map](internals/README.md), [engine](engine.md)).

## How a request gets here

The server's accept loop sends every TLS connection that did not choose
the `ratatoskr/1` ALPN id to `urdr-server`'s `websocket::serve`
([server internals](server-internals.md)). That code takes `/ratatoskr`
upgrades and Studio's paths and hands everything else to
`HttpService::serve`, which runs HTTP/1.1 with hyper on the same
connection. `Api::router` builds an axum `Router` from the `ROUTES`
table in `lib.rs`.

| Module | What it does |
| --- | --- |
| `lib.rs` | `Api` (the engine, users, tokens, login limits, open transactions, body limit), `ROUTES`, the database, collection and document handlers |
| `auth.rs` | Who is calling: Basic or bearer token, login limits, the cross-site check |
| `query.rs`, `transform.rs`, `validate.rs` | `POST /v1/query`, `/v1/transform`, `/v1/validate` |
| `txn.rs` | Transactions across requests |
| `format.rs` | JSON or XML answers, by `Accept` |
| `error.rs` | Maps each `EngineError` code to an HTTP status and a `{"code", "message"}` body |

Engine calls block, so every handler runs its engine work on Tokio's
blocking pool, as the Ratatoskr connections do.

## The route table is the contract

`ROUTES` lists every method and path. Two things are checked against it:

- the router is built from it, so a route cannot be served without being
  listed;
- `tests/openapi.rs` checks that `docs/http-api.openapi.json` describes
  exactly those routes, no more and no fewer.

So a new route means three edits in one change: the handler, its row in
`ROUTES`, and its entry in the OpenAPI file. Add its description to
`docs/http-api.md` too.

## Logging in

A Ratatoskr client proves its password with SCRAM and never sends it.
HTTP Basic does send it, inside TLS, so the API has to check it against
the stored SCRAM credential itself (`auth.rs`):

- **Basic.** The password is run through the same key derivation as at a
  SCRAM login, and the result is compared with the stored `StoredKey`.
  That costs milliseconds of CPU on purpose, which is what makes
  guessing slow. An unknown user is checked against a **fake credential**
  derived from the server's `login-secret`, so the answer takes as long
  and looks the same, and nobody can tell which user names exist.
- **Limits on checks.** At most 4 checks run at once (`CONCURRENT_CHECKS`),
  because they share the blocking threads with queries. A request that
  waits more than 2 s for one gets `429 urdr:HTTP0007`. Failed logins
  from one address double a waiting time from 1 s up to 60 s
  (`urdr:HTTP0006`, with `Retry-After`).
- **Tokens.** `POST /v1/tokens` returns 32 random bytes, base64url
  encoded. The server keeps only each token's SHA-256, so a memory dump
  does not leak usable tokens. With it, it keeps the user's `StoredKey`
  at the time, so a new password, or dropping the user, ends their tokens.
  A token lives an hour; a user holds at most 20 and the server at most
  10,000, the oldest going first. Tokens live in memory only, and a
  restart ends them all.
- **Browsers.** A browser attaches a remembered Basic login to requests
  that other sites cause it to make. So a request marked
  `Sec-Fetch-Site: cross-site` is refused (`403 urdr:HTTP0005`), and
  queries are accepted only as `application/json`. Browsers send that
  across sites only after a preflight request, and the server never
  approves one.

## Transactions without a connection

Over Ratatoskr a transaction belongs to a connection. HTTP has none, so
`txn.rs` gives each transaction a random id that only its own user can
use. To anyone else it answers `404 urdr:TXN0003`, exactly as an ended
one does, so ids cannot be probed. A request with the
`Urdr-Transaction: ID` header runs as a step of that transaction. A
transaction lives until it is committed, rolled back, or idle for the
engine's transaction timeout. A user may hold 16 at once
(`urdr:HTTP0010` beyond that).

## Answers

`format.rs` picks JSON (the default) or XML from `Accept`, `406` when
neither is acceptable. A query answer is computed whole before it is
sent, under the server's memory and result-size limits, because a status
code cannot change once the body has started. `error.rs` is the one
place that maps codes to statuses; `docs/http-api.md` lists the table.
