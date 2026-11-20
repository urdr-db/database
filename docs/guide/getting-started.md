# Getting started

Urdr is one program, `urdr`, with five commands:

| Command | What it does |
| --- | --- |
| `urdr init` | Creates a data directory and the built-in `admin` user. |
| `urdr serve` | Runs the server. |
| `urdr shell` | Connects to a server and runs queries and commands interactively. |
| `urdr import` | Loads an XML file or a folder tree into a running server. |
| `urdr compact` | Shrinks a database's files on a running server (see [Compaction](compaction.md)). |

## First start

```sh
# Pick the admin password, or leave it unset to have one generated.
export URDR_ADMIN_PASSWORD='a long passphrase'
urdr init --data-dir ./urdr-data --self-signed --hostname localhost
urdr serve --data-dir ./urdr-data --listen 127.0.0.1:7878
```

`--self-signed` makes a TLS certificate for testing. TLS is the encryption
web browsers use for `https`; Urdr always requires it. A self-signed
certificate encrypts just as well as a bought one, but clients do not trust
it automatically, so you hand them the file `urdr-data/tls/server.crt`:

```sh
urdr shell --ca urdr-data/tls/server.crt
```

Without `URDR_ADMIN_PASSWORD`, `init` writes a random password to
`urdr-data/security/initial-admin-password`, readable only by you.

For Docker, production certificates and the layout of the data directory,
see [`docs/server.md`](../server.md).

## Ways to talk to the server

One port (7878 by default) serves all of these:

- **Ratatoskr**, Urdr's binary protocol, used by the shell and the
  TypeScript client (`clients/`). Spec: [`spec/protocol`](../../spec/protocol).
- **WebSocket** at `/ratatoskr`, the same protocol for browsers.
- **HTTP API** under `/v1`, for any language with an HTTP library. See
  [`docs/http-api.md`](../http-api.md).

## Loading data

```sh
URDR_PASSWORD=... urdr import --ca urdr-data/tls/server.crt ./dictionary dict haller
```

This stores every `.xml` file under `./dictionary` in database `dict`,
collection `haller`; sub-folders become sub-collections. Importing the same
folder again replaces changed documents. Details:
[`docs/shell.md`](../shell.md#importing-files).
