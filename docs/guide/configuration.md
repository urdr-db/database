# Configuration reference

Every setting you can change today, in one place. A setting can come from
three places, and the more specific one wins:

1. **Built-in default** (the "Default" column below).
2. **Config file** `urdr.toml` in the data directory, or the file named
   with `--config`.
3. **Command-line flag**, which overrides the file. A list given as flags
   (such as several `--allow-folder`) replaces the file's list entirely.

The config file is strict on purpose: an unknown or misspelled key stops
the server at start, rather than being quietly ignored and leaving you
with a default you did not want. When a file is used, the server says
which one on standard error. Relative paths in the file are relative to
the file's folder.

## `urdr serve`

| Flag | `urdr.toml` key | Default | What it does |
| --- | --- | --- | --- |
| `--data-dir DIR` | (flag only) | `urdr-data` | Where databases, users and certificates live. Flag only, because the config file lives inside it. |
| `--config FILE` | (flag only) | `<data-dir>/urdr.toml` if it exists | The config file to read. |
| `--listen ADDR` | `listen` | `127.0.0.1:7878` | Address and port. `127.0.0.1` accepts only local connections; use `0.0.0.0` to accept connections from other machines. |
| `--cert FILE` | `cert` | `<data-dir>/tls/server.crt` | TLS certificate chain (PEM). |
| `--key FILE` | `key` | `<data-dir>/tls/server.key` | TLS private key (PEM). |
| `--timezone OFFSET` | `timezone` | `Z` (UTC) | The timezone queries assume for dates and times written without one, and the one `current-dateTime()` reports: `+01:00`, `-05:00` or `Z`. A fixed offset, so it does not follow daylight saving. A query sent over HTTP can ask for its own. |
| `--max-query-memory SIZE` | `[limits] query_memory` | `1GiB` | Most memory one query may hold while it runs. `0` turns the limit off. Over it: error `urdr:LIMT0001`. |
| `--max-result-size SIZE` | `[limits] result_size` | `256MiB` | Most bytes of results one query may return. `0` turns it off. Over it: `urdr:LIMT0002`. |
| `--cache-size SIZE` | `[storage] cache` | `1GiB` | Most memory each database keeps its pages in. Memory is taken only as pages are read, so small databases use little. Lower it on a small machine with several large databases; raise it if loads of very large databases are slow. |
| `--allow-folder DIR` | `[sandbox] folders` | none | A folder queries may read and write. Repeatable. |
| `--allow-host PATTERN` | `[sandbox] hosts` | none | A host queries may connect to: `example.org`, `*.example.org`, optionally `:PORT`. Repeatable. |
| `--allow-program PATH` | `[sandbox] programs` | none | A program queries may run. Repeatable. |

Sizes are bytes, or a string ending in `KiB`, `MiB` or `GiB` (powers of
1024). The sandbox settings and the query limits are explained in
[Users, security and limits](security.md).

A complete example file:

```toml
listen = "0.0.0.0:7878"
cert = "tls/server.crt"
key = "tls/server.key"
timezone = "+01:00"

[limits]
query_memory = "1GiB"
result_size = "256MiB"

[storage]
cache = "1GiB"

[sandbox]
folders = ["/srv/urdr/import"]
hosts = ["*.example.org"]
programs = []
```

## `urdr init`

| Flag | Default | What it does |
| --- | --- | --- |
| `--data-dir DIR` | `urdr-data` | Directory to create. |
| `--self-signed` | off | Also make a self-signed TLS certificate in `<data-dir>/tls/`. |
| `--hostname NAME` | `localhost` | Name the self-signed certificate is valid for. Repeatable. |

## Client commands (`urdr shell`, `urdr import`, `urdr compact`)

These share the connection options:

| Flag | Default | What it does |
| --- | --- | --- |
| `--host`, `-H` | `localhost:7878` | Server to connect to. |
| `--user`, `-u` | `admin` | User to log in as. |
| `--ca FILE` | system roots | Certificate to trust, such as a self-signed `server.crt`. |
| `--server-name NAME` | the host | Name the server's certificate must carry, if different from the host. |

`urdr shell` also takes `--format auto|xml|json|adaptive|text|html|xhtml`,
`--raw`, `-c STATEMENT` and `-f FILE`; see [`docs/shell.md`](../shell.md).
The output method decides how results are written out: as XML, JSON,
plain text and so on. The default, `auto`, lets each query choose with
its own `declare option output:method "..."`, and uses `xml` for a query
that does not say. A method you set with `--format` or `\format` wins
over the query's own choice (decision `output-precedence`).
`urdr import` takes `--compact` and `--no-compact`; see
[Compaction](compaction.md).

## Environment variables

| Variable | Used by | What it does |
| --- | --- | --- |
| `URDR_ADMIN_PASSWORD` | `urdr init` | The `admin` password (at least 8 characters). Unset: a random one is written to `security/initial-admin-password`. |
| `URDR_PASSWORD` | shell, import, compact | Your password, so you are not asked for it. |
| `URDR_NEW_PASSWORD` | shell `\create-user`, `\password` | The new password, for scripts, instead of asking twice. |
| `URDR_HISTFILE` | shell | Where to keep command history. Default `~/.urdr_history`. |

## Fixed limits

These cannot be changed yet:

| Limit | Value |
| --- | --- |
| Largest message (frame) a client may send | 16 MiB |
| Largest stored document | 512 MiB |
| Time from connecting to logging in | 30 s |
| Size of each result frame sent | 256 KiB, or the client's own limit if smaller |
| Outgoing frames queued per connection | 32 |

A query has no time limit unless the client sets one (`Execute.timeout_ms`
in the protocol, `\timeout MS` in the shell). Over it: `urdr:TIME0001`.

## Settings per collection or index

Indexes and full-text search have their own options, set per collection.
They are on their own pages: [Indexes](indexes.md) and
[Full-text search](full-text.md).
