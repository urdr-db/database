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
| `--max-query-memory SIZE` | `[limits] query_memory` | `2GiB` | Most memory one query may hold while it runs. An XML document it reads or parses counts at the size of its tree, about four to six times its file, so the default allows files of about 280 MB. `0` turns the limit off. Over it: error `urdr:LIMT0001`. |
| `--max-query-memory-total SIZE` | `[limits] query_memory_total` | half the machine's or container's memory; `8GiB` on macOS and Windows | Most memory all queries and transformations together may hold, counted as `query_memory` counts it. A query that needs more while the others hold it all fails with `urdr:LIMT0005` ("busy, try again later"). `0` turns it off. See [Memory](#memory). |
| `--max-result-size SIZE` | `[limits] result_size` | `256MiB` | Most bytes of results one query may return. `0` turns it off. Over it: `urdr:LIMT0002`. |
| `--max-query-time TIME` | `[limits] query_time` | `5m` | Longest one query or transformation may run, its wait for a turn included. A client may ask for less, never more. `0` turns it off. Over it: `urdr:TIME0001`. Raise it for long batch jobs. |
| `--max-running-queries N` | `[limits] running_queries` | 4 per processor core | Most queries and transformations running at once, for all users together; more wait for their turn. `0` turns it off. |
| `--max-query-cores N` | `[limits] query_cores` | `0`: the machine's cores, up to 4 | Most threads one query or transformation runs the turns of its loops on. `1` keeps every query on one thread. The result is the same for every number. Each thread may hold `query_memory`. At most 64. Where it is `0` or not given, an administrator can set the number while the server runs ([Changing the threads of a query](security.md#changing-the-threads-of-a-query-while-the-server-runs)); a number given here holds over theirs. |
| `--max-query-helper-threads N` | `[limits] query_helper_threads` | 1 per processor core | Most threads all queries together start beside the one each runs on. A query that finds none free runs on the threads it has. `0` keeps every query on one thread. |
| `--max-connections N` | `[limits] connections` | `512` | Most connections open at once; more are closed straight away. `0` turns it off. |
| `--max-connections-per-address N` | `[limits] connections_per_address` | `64` | Most connections open at once from one address (IPv6: one `/64`). Raise or turn it off behind a proxy, where everyone has the proxy's address. |
| `--max-requests-per-connection N` | `[limits] requests_per_connection` | `64` | Most requests one connection may have running; more fail with `urdr:LIMT0003`. |
| `--max-upload-buffer SIZE` | `[limits] upload_buffer` | `512MiB` | Most bytes one connection's unfinished uploads may hold while their pieces arrive. Over it: `urdr:LIMT0004`. |
| `--upload-timeout TIME` | `[limits] upload_timeout` | `60s` | Longest an upload sent in pieces may wait for its next piece. Over it: `urdr:TIME0002`. |
| `--max-document-size SIZE` | `[limits] document_size` | `512MiB` | Largest document or binary resource that may be stored, through Ratatoskr or HTTP, and largest HTTP request body. The whole document is held in memory while it is stored. `0` turns the limit off. Over it: `urdr:DOC0001`, or over HTTP `413` with `urdr:HTTP0009`. |
| `--transaction-idle-time TIME` | `[limits] transaction_idle_time` | `5m` | How long an open transaction may go unused before the server rolls it back, so a client that went away cannot hold up compaction or keep old versions of changed data on disk. At least `1s`; `0` is refused for that reason. |
| `--cache-size SIZE` | `[storage] cache` | `1GiB` | Most memory each database keeps its pages in. Memory is taken only as pages are read, so small databases use little. Lower it on a small machine with several large databases; raise it if loads of very large databases are slow. |
| `--document-cache SIZE` | `[storage] document_cache` | `256MiB` | Most memory the server keeps read documents in between requests, for all databases together, so that a query or a transformation of a whole document does not read it from disk and build its tree again. The documents used longest ago go first. Lower it on a small machine; raise it if the same large documents are transformed or queried again and again. `0` keeps none. |
| `--disk-reserve SIZE` | `[storage] disk_reserve` | `256MiB` | Free disk space to keep, like a car's reserve tank. While less is free, nothing new is stored, but you can still read, delete and compact, so you can always make room from inside Urdr ([When the disk gets full](compaction.md#when-the-disk-gets-full)). Lower it on a very small disk. `0` keeps nothing. |
| `--index-build-threads N` | `[indexes] build_threads` | `0` (automatic) | Threads that building a full-text index, or rebuilding a value index after a bulk import, may use. `0` uses as many as the machine runs at once, up to 8; at most 64. Fewer leave more of the CPU to queries while an index is built; more finish the build sooner. The index comes out the same either way. |
| `--allow-folder DIR` | `[sandbox] folders` | none | A folder queries may read, by `file:` URI or with the EXPath `file:` functions, but not change ([Sandbox](security.md#sandbox-what-queries-can-reach)). Repeatable. |
| `--allow-folder-write DIR` | `[sandbox] write_folders` | none | A folder queries may also write in: create, change, move and delete files and folders with `file:write` and its relatives ([Writing files](security.md#writing-files-with-file)). Repeatable. |
| `--allow-folder-root DIR` | `[sandbox] folder_roots` | none | A folder under which administrators may open more folders to queries while the server runs, with `\open-folder` ([Opening folders and hosts](security.md#opening-folders-and-hosts-while-the-server-runs)). It opens nothing by itself. Repeatable. |
| `--allow-host PATTERN` | `[sandbox] hosts` | none | A host queries may fetch from: `example.org`, `*.example.org`, optionally `:PORT`, over `https:`; `http://name[:PORT]` also allows plain `http:` ([Sandbox](security.md#fetching-from-hosts-in-queries)). Repeatable. |
| `--allow-program PATH` | `[sandbox] programs` | none | A program queries may run. Repeatable. |
| `--allow-schema-host PATTERN` | `[schemas] hosts` | none | A web site the server may download schemas from when someone checks a document against a schema on the web: `tei-c.org`, `*.example.org`, optionally `:PORT`. Repeatable. HTTPS only; each schema is downloaded once and kept. Administrators can add more sites while the server runs. See [Checking documents against a schema](validation.md#schemas-on-the-web). |
| `--max-schema-size SIZE` | `[schemas] max_file_size` | `32MiB` | Largest schema file the server downloads. A bigger one fails with `urdr:SCHM0001`. |
| `--studio DIR` | `[studio] dir` | none (no Studio) | Serve Urðr Studio, the web app, under `/studio/` from this folder of a built Studio (the unpacked `urdr-studio-VERSION.zip` of a [Studio release](https://github.com/urdr-db/studio/releases), or `studio/dist` of a build of urdr-db/studio). The files are read once, at start. The Docker image sets it. See [Using Studio](studio.md). |
| `--allow-origin ORIGIN` | `[websocket] origins` | none | A web site, such as `https://studio.example.org`, whose pages may connect over WebSocket besides the server's own. Written `scheme://host[:port]` with nothing after it. Repeatable. See [Users, security and limits](security.md#which-web-pages-may-connect). |
| `--log-file FILE` | `[log] file` | none (memory only) | Also append every login and request the server logs to this file, one JSON object per line. See [the request log](security.md#the-request-log). |
| `--log-keep N` | `[log] keep` | `10000` | How many of the newest logins and requests the server keeps in memory for administrators to read (`ReadServerLog`, Studio's Logs page). Each takes up to about 5 KB. `0` keeps none; the log file still gets every one. |
| `--log-format FORMAT` | `[log] format` | `text` | How the server writes its own events (start, databases opened, listen address, failures) to standard error: `text`, one line per event for people, or `json`, one JSON object per line for log collectors. See [Monitoring](monitoring.md). |
| `--log-level LEVEL` | `[log] level` | `info` | The least severe of those events written: `error`, `warn`, `info`, `debug` or `trace`. |
| `--metrics-listen ADDR` | `[metrics] listen` | none (off) | Also answer `GET /metrics` for Prometheus on this address, such as `127.0.0.1:9187`, in plain HTTP and without a login. The server warns at start if the address is not a loopback one. See [Monitoring](monitoring.md). |
| `--backups-folder DIR` | `[backups] folder` | `<data-dir>/backups` | Where backups are kept, made by hand or by the schedule, and where `urdr upgrade` backs up. Point it at a second disk or a network share mounted on this machine, so a backup survives the loss of the databases' disk. Relative to the config file in the file. A folder set here must exist; the server refuses to start without it, so an unmounted share cannot fill the local disk. See [Backups](backups.md#where-backups-live). |
| `--backup-every TIME` | `[backups] every` | none (off) | Back up every database (or those of `databases`) this often, such as `24h` or `6h`; at least `1m`. Requests go on while a database is copied, somewhat more slowly. See [Scheduled backups](backups.md#scheduled-backups). |
| `--backup-at HH:MM` | `[backups] at` | none | The time of day of the first scheduled backup, such as `03:00`, in `timezone`; each next one comes `every` later. A server started within that minute backs up at once. Without it, the first comes `every` after the start. Needs `every`. |
| `--backup-keep N` | `[backups] keep` | `7` | How many scheduled backups of each database to keep: after each new one, older scheduled ones beyond this are deleted. Backups made by hand are never deleted, nor counted. `0` keeps all. |
| `--backup-database NAME` | `[backups] databases` | all | A database the schedule backs up. Repeatable. Needs `every`. |
| `--upgrade` | (flag only) | off | Before serving, upgrade databases written in an older data format, as `urdr upgrade` does, instead of refusing to open them. See [Upgrading Urdr](upgrading.md). |

Sizes are bytes, or a string ending in `KiB`, `MiB` or `GiB` (powers of
1024). Times are seconds, or a string ending in `ms`, `s`, `m` (or `min`)
or `h`, such as `"90s"` or `"5m"`. The sandbox settings and the query limits are explained in
[Users, security and limits](security.md), and values to pick for your
machine in [Running a server in production](production.md).

A complete example file:

```toml
listen = "0.0.0.0:7878"
cert = "tls/server.crt"
key = "tls/server.key"
timezone = "+01:00"

[limits]
query_memory = "2GiB"
query_memory_total = "8GiB"
result_size = "256MiB"
query_time = "5m"
connections = 512
connections_per_address = 64
document_size = "512MiB"
transaction_idle_time = "5m"

[storage]
cache = "1GiB"
disk_reserve = "256MiB"

[indexes]
build_threads = 0

[sandbox]
folders = ["/srv/urdr/import"]        # read only
write_folders = ["/srv/urdr/export"]  # read and write
folder_roots = ["/srv/editions"]      # administrators may open folders here
hosts = ["*.example.org"]
programs = []

[schemas]
hosts = ["tei-c.org", "www.tei-c.org"]
max_file_size = "32MiB"

[studio]
dir = "/usr/share/urdr/studio"

[websocket]
origins = ["https://studio.example.org"]

[log]
file = "/var/log/urdr/requests.jsonl"
format = "json"
level = "info"
keep = 10000

[metrics]
listen = "127.0.0.1:9187"

[backups]
folder = "/mnt/nas/urdr-backups"
every = "24h"
at = "03:00"
keep = 7
```

### Memory

Two settings keep queries from taking more memory than the machine has. Picture a shared bank account with a card for each query: `query_memory` is the spending limit on one card, and `query_memory_total` is the balance of the account all cards draw on.

- **What counts.** What a query holds while it runs: the items it collects (a sorted path result, a variable's value), the files it reads, and every XML tree it builds from text, at the tree's real size. A tree is about four to six times as large as its XML: a TEI dictionary about 4.6 times, a file of long text 3.5 times, a file of tiny records 6.4 times. That covers `doc()` and `collection()` of files and web addresses, `parse-xml()`, `json-to-xml()`, XML sent as a query variable, and a transformation's parameters and source text.
- **Documents of stored collections** count at the size of their trees too, but do not stop a query: when they take too much, it puts some back and reads them again when it needs them, which is slower (decision `documents-put-back`). In all queries together they leave the last quarter of `query_memory_total` to everything else.
- **While a document is read**, the query counts about five times its size, a quarter more when a large file is read on several threads, plus the file itself. It counts this before it reads the file, so a file too large for the query is refused with `urdr:LIMT0001` and a message saying how much it would take, without being read.
- **One query** over `query_memory` stops with `urdr:LIMT0001`. Sending it again will fail the same way: make the query smaller, or raise the limit.
- **All queries** together over `query_memory_total`: the query that needs more stops at once with `urdr:LIMT0005`. That one means the server is busy, so the same query may run when fewer others do. It does not wait, because a query waiting for memory holds what it has, and two of them could wait for each other forever. The HTTP API answers it with `503`.
- **Defaults.** 2 GiB for one query, enough for files of about 280 MB. Half the server's memory for all queries: the machine's, or the container's limit when that is lower. On macOS and Windows, where the server cannot read it yet, 8 GiB. The other half stays free for the page caches, connections and the system. The server prints both numbers when it starts.
- **Index checks** (`urdr check`) are not queries, so neither setting counts what they hold. One runs at a time on a server instead, since 0.7.1 (see [Checking the indexes](indexes.md#checking-the-indexes)).
- **Sizing.** For files larger than 280 MB, raise `query_memory` to about seven times the largest file. Keep `query_memory_total` well below the machine's memory, and at least as large as `query_memory`: the server warns at startup when it is smaller.

## `urdr init`

| Flag | Default | What it does |
| --- | --- | --- |
| `--data-dir DIR` | `urdr-data` | Directory to create. |
| `--self-signed` | off | Also make a self-signed TLS certificate in `<data-dir>/tls/`. |
| `--hostname NAME` | `localhost` | Name the self-signed certificate is valid for. Repeatable. |
| `--exists-ok` | off | Do nothing, and succeed, if the data directory is already initialized. For scripts and containers that run `init` on every start. |

## `urdr upgrade`

Brings every database in the data directory to this build's data format;
see [Upgrading Urdr](upgrading.md). Stop the server first.

| Flag | Default | What it does |
| --- | --- | --- |
| `--data-dir DIR` | `urdr-data` | The data directory. |
| `--check` | off | Only report which databases need an upgrade; change nothing. |

## Client commands (`urdr shell`, `urdr import`, `urdr export`, `urdr compact`, `urdr check`, `urdr backup`, `urdr upload-backup`)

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
[Compaction](compaction.md). It also takes `--no-bulk`, which keeps each
collection's value index up to date document by document even for an
import of 16 MB or more; see
[Indexes](indexes.md#bulk-imports-building-the-value-index-at-the-end).
By default `urdr import` stores only XML documents, schemas, stylesheets
and query files, and says how many other files it skipped. `--all` (off
by default) stores every other file of the folder too, such as images,
PDFs and CSS, byte for byte as binary resources; hidden files and
folders are still skipped. The shell's `\import SOURCE DB COLLECTION
--all` does the same (decision `import-all-files`). Every import skips
eXist-db's `__contents__.xml` backup descriptors.
`urdr backup` takes `--id ID` to download a backup the server already
has instead of making one now; see [Copying a backup to another
machine](backups.md#copying-a-backup-to-another-machine).

## Environment variables

| Variable | Used by | What it does |
| --- | --- | --- |
| `URDR_ADMIN_PASSWORD` | `urdr init` | The `admin` password (at least 8 characters). Unset or empty: a random one is written to `security/initial-admin-password`. Empty counts as unset because a container often passes the variable on without a value. |
| `URDR_PASSWORD` | shell, import, compact | Your password, so you are not asked for it. |
| `URDR_NEW_PASSWORD` | shell `\create-user`, `\password` | The new password, for scripts, instead of asking twice. |
| `URDR_HISTFILE` | shell | Where to keep command history. Default `~/.urdr_history`. |

## Fixed limits

These cannot be changed yet:

| Limit | Value |
| --- | --- |
| Largest message (frame) a client may send | 16 MiB |
| Time from connecting to logging in | 30 s |
| Size of each result frame sent | 256 KiB, or the client's own limit if smaller |
| Outgoing frames queued per connection | 32 |
| How deeply function calls may nest | as deep as the 16 MiB stack of a query thread allows: about 1,200 levels of a plain recursive function, fewer when each level does more |
| Length of a document or element name | about 950 bytes |
| How deeply elements may nest | about 120 to 400 levels, depending on how many siblings each level has |

The last two come from how storage cuts data into entries of about 1 KB
(decision `entry-size-limit`): a name and a node's position label have
to fit into one entry whole. Real documents stay far below them (TEI
editions nest about 10 to 40 levels). A document over them is refused
with `urdr:STOR0001` rather than stored damaged.

The limit on nested function calls is there so that a function that
calls itself without end stops with a clear error instead of crashing
the server. Each call needs a little memory on the thread's **stack**,
a fixed scratch area every thread has, like the height of a stack of
plates on a tray. The server measures how much of the stack is left at
each call and stops a query with `urdr:LIMT0002` before it runs out,
so the depth you get depends on how much each level holds, not on a
fixed count. In earlier versions the limit was a count of 200 calls. The
same holds for templates in a stylesheet and for key expressions of a
range index (there the error is `urdr:INDX0001`). Stylesheets and
XPath that Studio runs offline in the browser still stop at a count of
200 nested calls, also with `urdr:LIMT0002`. A program that embeds
the engine through the Rust API gets the same by calling
`urdr_engine::set_thread_stack` on each thread that runs queries; a
thread that does not say keeps the old count of 200.

An open transaction (see [Changing documents](updates.md)) that no step
has used for **five minutes** is rolled back; `transaction_idle_time`
above changes that. Over HTTP, one user may hold at most **16** open
transactions at once.

A query may run for at most five minutes (`--max-query-time`); a client
can ask for less (`Execute.timeout_ms` in the protocol, `\timeout MS` in
the shell). Over it: `urdr:TIME0001`.

## Settings per collection or index

Indexes and full-text search have their own options, set per collection.
They are on their own pages: [Indexes](indexes.md) and
[Full-text search](full-text.md).
