# Inside the server (`urdr-server`)

This page is for people changing the server. To run one, see
[`docs/server.md`](server.md) and the [user guide](guide/README.md).

`urdr-server` is the `urdr` binary. It does no database work of its own:
it accepts connections, logs users in, turns protocol messages into calls
on the engine ([engine](engine.md)), and sends the answers back. It sits
in layer 7 with the protocol, the HTTP API and the clients
([the internals map](internals/README.md)).

| Module | What it does |
| --- | --- |
| `main.rs` | The command line: `init`, `serve`, `upgrade`, `shell`, `import`, `compact`, `check`; builds the Tokio runtime |
| `config.rs` | Reads `urdr.toml` and merges it with the flags (decision 72) |
| `datadir.rs` | Creates and checks the data directory: `security/`, `tls/`, `databases/` |
| `tls.rs` | The TLS 1.3 configuration and self-signed certificates |
| `lib.rs` | `Server`: the accept loop and the choice between the raw protocol and HTTP |
| `connection.rs` | One Ratatoskr session: handshake, login, requests |
| `websocket.rs`, `web.rs` | HTTP on the same port: WebSocket upgrades, Studio's files, the origin check |
| `backend.rs` | The `Backend` trait the connection code calls, implemented by `urdr_engine::Engine` |
| `admin.rs` | Converts user, role and grant messages to engine types |
| `log.rs` | The request log administrators read over the protocol |
| `diagnostics.rs` | The server's own log on standard error |
| `metrics.rs` | Counters and timings, and the optional Prometheus page |
| `schema_tls.rs` | rustls for the engine's schema downloads |

## From TCP to a session

The accept loop (`Server::run` in `lib.rs`) spawns one Tokio task per
connection. Each task does this:

1. **TLS handshake**, TLS 1.3 only, with the aws-lc-rs crypto provider
   (decision `tls-library`). Clients that offer it get the post-quantum
   key exchange `X25519MLKEM768`; others get X25519 or a NIST curve. The
   handshake must finish within the handshake timeout, or the task just
   ends.
2. **Pick the front end by ALPN.** ALPN is the field in which a TLS
   client says which protocol it will speak. The server offers two:
   `ratatoskr/1` and `http/1.1` (never `h2`, where WebSocket needs another
   handshake).
   - `ratatoskr/1` goes to `connection::serve_connection`, the raw
     protocol.
   - Anything else goes to `websocket::serve`, which reads one HTTP
     request head. `GET /ratatoskr` with a WebSocket upgrade to
     subprotocol `ratatoskr.v1` from an allowed origin becomes a
     Ratatoskr session over WebSocket. Studio's paths are answered from
     memory. Every other path goes to the HTTP API (`urdr-http-api`).
3. **Channel binding.** For the raw protocol, the server exports keying
   material from the TLS session (label `EXPORTER-Channel-Binding`, RFC
   9266). SCRAM-SHA-256-PLUS mixes it into the login proof, so a login
   cannot be relayed through another TLS connection, such as a
   man-in-the-middle's. Browsers cannot read it, so WebSocket logins use
   plain SCRAM-SHA-256 ([security/authentication](security/authentication.md)).

Over WebSocket, `WsRead` checks that each binary message holds exactly
one frame and hands the bytes to the same frame reader as TCP; `WsWrite`
cuts the writer's stream back into one message per frame. Everything
after the upgrade is the same code as the raw protocol.

## Inside a connection

`connection.rs` runs two halves:

- **The reader** decodes frames (`urdr-protocol`), enforces the session's
  state (`Hello`, then login, then requests) and starts **one task per
  request**, keyed by the request id the client chose. That is why one
  connection can run several queries at once, and why `Cancel` can name
  the one to stop.
- **The writer** owns the socket's write half and sends frames from a
  **bounded queue** (32 frames by default). A request that produces
  results waits when the queue is full. A client that stops reading
  therefore slows only its own requests, and the server never buffers
  without limit. This is called back-pressure.

Engine calls block: they wait on a database's worker thread, or evaluate
a query. So they run in `tokio::task::spawn_blocking`, on Tokio's
blocking pool, never on the async threads that move bytes. The runtime
gives its threads a 16 MiB stack (`QUERY_THREAD_STACK`). Parsing,
planning and evaluating recurse once per nesting level, and a stack
overflow would abort the whole process, so the stack is sized for the
deepest query the parser accepts.

**Ending a connection.** On a fatal error, such as an oversized frame,
the server sends `Error` and `Goodbye`, closes its side, and then reads
and discards what the client still sends, for up to 2 s or 4 MiB. Closing
a socket with unread data makes the kernel send a reset, and the client
could lose the error message before it reads it.

## The data directory at start

`datadir::load` refuses to start on Unix when `security/` or a file in it
can be read or written by another account, or when another account can
write to the data directory. Whoever can change these files can make
themselves administrator. The files outside `databases/` are
configuration files, read with the standard library. Database files are
opened only through `urdr-io`, by the engine (architecture invariant 4).

## Logs and metrics

The server keeps three separate streams of information. Mixing them up
is a common source of confusion:

| | What | Where | Who reads it |
| --- | --- | --- | --- |
| **Diagnostic log** (`diagnostics.rs`) | What the server itself does: start, databases opened, a listener failing | Standard error, via `tracing`, as text or JSON (`--log-format`, `--log-level`) | Operators, `systemd`, container runtimes |
| **Request log** (`log.rs`) | Every login attempt and every request of a session | In memory, the newest 10,000; optionally appended to `--log-file` as JSON lines | Administrators, over the protocol (`ReadServerLog`) and in Studio |
| **Metrics** (`metrics.rs`) | Counts and timings: connections, requests, logins, HTTP requests, database sizes | In memory; `GET /metrics` in Prometheus format on `--metrics-listen` | Monitoring systems, administrators via `ReadMetrics` |

Some details:

- **The request log needs no help from the code that runs requests.** A
  connection opens a `Journal` once its user has logged in. The journal
  holds the requests still running, and writes each one to the log when
  that request's last frame is queued. Query text is cut at 4 KiB. A
  separate thread appends to the log file, so no request waits on the
  disk.
- **The metrics page has no login.** That is why it is off unless
  `--metrics-listen` names an address, and why the server warns when that
  address is not a loopback one. The page holds no query text, document
  or user name, only database names in `urdr_database_size_bytes`.

## Testing the server without the engine

The connection code calls the engine only through the `Backend` trait.
Tests can therefore drive the protocol against a stand-in backend
(`TestBackend` in `tests/protocol.rs`), and
the integration tests in `crates/urdr-server/tests/` start a real server
on a temporary data directory. `tests/shell.rs` runs the shell against
it, restart included.
