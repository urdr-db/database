# Track: Urðr Studio

Urðr Studio is a web client for administering Urdr and trying XQuery and XPath interactively. It runs in a browser, served from a container, and talks to the server over the Ratatoskr protocol's WebSocket transport (spec/protocol §1) through the TypeScript client `@urdr/client`. A desktop wrapper can reuse the same UI later.

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| ST-D1 | What Studio is built with | Decided (decision `studio-client`): a TypeScript web app on `@urdr/client` over WebSocket, with CodeMirror for the editor |
| ST-D2 | How clients list databases, collections and documents | Decided (decision `listing-requests`): `ListDatabases` and `ListCollection` requests in the protocol |
| ST-D3 | What the first version covers | Decided: the query workbench and the database browser; admin screens follow |
| ST-D4 | How Studio looks | Decided (decision `studio-design`): the design language in `docs/studio/design.md` |
| ST-D5 | Which theme Studio opens in | Open: follow the system setting is recommended |
| ST-D6 | How Studio shows the server's own log | Decided (decision `server-log`): the server keeps its newest requests in memory, and in a file if asked; administrators read them with `ReadServerLog` |

## Packages

### ST-01 Listing requests (spec)
- **Location:** `spec/protocol`, `urdr-protocol`, `clients/typescript` (generated code). **Review** (`spec/protocol`).
- **Do:** the `ListDatabases` and `ListCollection` requests and the `ResourceList` answer (spec/protocol §4a); test vectors; the server answers both with `urdr:NIMP0001` until ST-02 lands.
- **Done when:** both codecs pass the new vectors.

### ST-02 Listing requests (implementation)
- **Crates:** `urdr-server`, `urdr-client`, `urdr-shell`; `clients/typescript`. **Depends on:** ST-01.
- **Do:** answer the requests from the engine's existing listing (`Session::databases`, `collections`, `list`), split over frames under the client's frame limit; `list_databases` and `list_collection` in the Rust and TypeScript clients; `\ls` in the shell.
- **Done when:** against a live server, a reader sees only the databases and collections they may read, a long listing arrives split and complete, and both clients list the same tree as the HTTP API.

### ST-03 Studio scaffold and workbench
- **Location:** `clients/studio`. **Depends on:** ST-01.
- **Do:** a Vite and TypeScript app with the design tokens of `docs/studio/design.md` in light and dark; the connect screen (saved servers, never with a password: the browser's password manager remembers it); the workbench: query tabs, CodeMirror with XQuery and XML highlighting, Run, Explain, output method, context document, timeout, streamed results with Load all and Cancel, errors shown at their span; the status line.
- **Done when:** end-to-end tests in a headless browser against a live server log in, run a query, cancel a long one, show an error at its span and switch themes; the app builds to static files with no server-side code.

### ST-04 Browser
- **Location:** `clients/studio`. **Depends on:** ST-02, ST-03.
- **Do:** the database tree on `ListCollection`, opened lazily; the collection listing; the document preview with highlighting; create and drop databases and collections, upload and delete documents, "query this collection".
- **Done when:** end-to-end tests create, browse, preview, upload and delete through the UI, and a reader sees no actions they may not take.

### ST-05 Serving and container
- **Crates:** `urdr-server`; `Dockerfile`, `docker-compose.yml`. **Depends on:** ST-03. **Review** (security: WebSocket origins).
- **Do:** the server checks the `Origin` of WebSocket upgrades against a configured list, which by default holds only the server's own origin; Studio's static files served by the server under `/studio/` when enabled; a compose file that publishes the server on `127.0.0.1` only, with TLS and login always on; a guide page on opening it to a network.
- **Done when:** a WebSocket upgrade from another origin is refused with `403`; `docker compose up` gives a working Studio on `https://localhost:7878/studio/` reachable only from the host.

### ST-06 Admin screens
- **Location:** `clients/studio`. **Depends on:** ST-04.
- **Do:** users, roles and grants; backups (back up, list, restore, delete); compaction; full-text and deferred value indexes.
- **Done when:** end-to-end tests run each admin action through the UI and see the permission rules of spec/protocol §4b and §4c hold.

### ST-07 Server log
- **Crates:** `urdr-protocol`, `urdr-server`, `urdr-client`; `clients/typescript`, `clients/studio`. **Depends on:** ST-03. **Review** (wire protocol).
- **Do:** the server keeps its newest logins and requests in memory, and appends them to a file if configured; `ReadServerLog` and `ServerLog` (spec/protocol §4d) let administrators read them; the Rust and TypeScript clients read it; Studio's Logs page shows it beside Studio's own log (decision `server-log`).
- **Done when:** protocol tests see logins, failed logins, requests, errors, cancelled and cut-off requests logged, a user who is not an administrator refused, even with `MANAGE_USERS`; the log file gets one JSON line per entry; the test vectors pass in Rust and TypeScript; an end-to-end test reads the server's log in Studio and sees a new request appear.

### ST-08 HTTP API requests in the server log, and `\log` in the shell
- **Crates:** `urdr-http-api`, `urdr-server`, `urdr-protocol`, `urdr-shell`; `clients/typescript`, `clients/studio`. **Depends on:** ST-07. **Review** (wire protocol).
- **Do:** every HTTP API request for a route is written to the server log as the Ratatoskr request that does the same, with two new `ServerLogEntry` fields, `http_route` and `http_status` (spec/protocol §4d, decision `server-log`); `\log [N | all]` in the shell prints the newest entries for administrators; the TypeScript client and Studio show HTTP entries as such.
- **Done when:** API tests see requests logged with their route, user, address, database, path, query and status, a cut-off request logged, and no body, credential or variable value in the log; a protocol test reads an HTTP request back with `ReadServerLog`; a shell test runs `\log`; the new test vector passes in Rust and TypeScript.
