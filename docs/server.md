# Running the server

`urdr` is the server binary (crate `urdr-server`, work package P1-22). It speaks the Ratatoskr protocol (`spec/protocol`) over TCP with TLS 1.3, ALPN id `ratatoskr/1`, default port 7878.

The same port also serves the HTTP API under `/v1` (see `docs/http-api.md`, decision 75).

Browsers cannot open raw TLS connections, so the same port also accepts WebSocket (spec/protocol §1 "WebSocket"). A TLS client that offers ALPN `ratatoskr/1` gets the raw protocol; one that offers `http/1.1`, or no ALPN at all, gets HTTP/1.1. There `/ratatoskr` is the WebSocket upgrade, `wss://HOST:7878/ratatoskr` with subprotocol `ratatoskr.v1`, and every other path belongs to the HTTP API; a request there that is not such an upgrade gets `426`. Each binary message carries one protocol frame. WebSocket clients log in with `SCRAM-SHA-256`, since a browser cannot reach the TLS channel binding.

A web page may open that WebSocket only from the server's own origin, `https://HOST:7878`, or from an origin listed with `--allow-origin` (decision `websocket-origin`); a page of any other site gets `403`. Clients that are not browser pages send no origin and are not affected.

With `--studio DIR`, the server also serves Urðr Studio, the web app for trying queries and administering the server, at `https://HOST:7878/studio/` (decision `studio-serving`). See [running Studio](https://github.com/urdr-db/studio/blob/main/docs/running.md) in urdr-db/studio.

> Pre-alpha. Data is stored on disk and survives restarts and crashes, but the file format may still change between builds. Queries run on the evaluator as far as it goes; unsupported constructs answer `urdr:NIMP0001`.

## First start

```sh
# Pick the admin password, or leave the variable unset to have one generated.
export URDR_ADMIN_PASSWORD='a long passphrase'
urdr init --data-dir ./urdr-data --self-signed --hostname localhost
urdr serve --data-dir ./urdr-data --listen 127.0.0.1:7878
```

`urdr init` creates the built-in `admin` user (see `docs/security/authentication.md`, decision 29). Without `URDR_ADMIN_PASSWORD` it writes a random password to `urdr-data/security/initial-admin-password`, readable only by its owner.

To try it, open the shell (see `docs/shell.md`):

```sh
urdr shell --ca urdr-data/tls/server.crt
```

### Stopping

Ctrl-C, or SIGTERM on Unix (what `kill`, `systemctl stop` and `docker stop` send), stops the server cleanly: it stops taking requests, then closes each database, which writes its changes into the data file (a checkpoint). After a large import that can take some seconds, about 11 s after a 1 GB import in our tests. Backups and compactions that run are ended, and leave nothing behind. Let it finish: a server killed outright (SIGKILL, or a container runtime that gives up waiting) loses nothing, but its next start replays the log and takes longer, up to a minute or more after a large import.

### Certificates

TLS needs a certificate. For production, pass a certificate chain and key in PEM form:

```sh
urdr serve --data-dir ./urdr-data --cert /etc/urdr/fullchain.pem --key /etc/urdr/privkey.pem
```

For tests and local use, `urdr init --self-signed` writes `urdr-data/tls/server.crt` and `server.key`, which `urdr serve` uses by default. A self-signed certificate encrypts just as well, but clients do not trust it automatically: give them the `server.crt` file as their trusted CA (for the TypeScript client, the `ca` option).

## Docker

Each release pushes an image to `ghcr.io/urdr-db/urdr` (decision 73). It holds only the static `urdr` binary and the Urðr Studio release named in `studio.lock` on a distroless base, runs as an unprivileged user (uid 65532) and keeps its data in the `/data` volume. The image is private: log in first with a GitHub account that has access (`docker login ghcr.io`), or build it yourself as shown at the end of this section. The quickest start is the compose file in the repository, which does all of this and opens Studio on this machine only (`docs/studio/running.md`). By hand, initialise the volume once, then start the server:

```sh
docker volume create urdr-data
docker run --rm -v urdr-data:/data -e URDR_ADMIN_PASSWORD='a long passphrase' \
  ghcr.io/urdr-db/urdr:VERSION init --data-dir /data --self-signed --hostname localhost
docker run -d --name urdr -p 127.0.0.1:7878:7878 -v urdr-data:/data ghcr.io/urdr-db/urdr:VERSION
```

`docker stop` waits 10 s before it kills the container; give it more time after large imports with `docker stop -t 120 urdr` (the compose file sets `stop_grace_period: 2m`). `-p 127.0.0.1:7878:7878` lets only this machine connect; leave out `127.0.0.1:` to open the port to the network. `init --exists-ok` does nothing when the volume is already set up, for scripts that run it on every start. The default command is `serve --data-dir /data --listen 0.0.0.0:7878 --studio /usr/share/urdr/studio`; arguments after the image name replace it, so `urdr.toml` in the volume works as usual, but give the whole command (`serve --data-dir /data ...`) when you want its `listen` setting, since the default command passes `--listen`. The image has no shell. To copy the self-signed certificate out for clients: `docker cp urdr:/data/tls/server.crt .`

Each release also pushes `ghcr.io/urdr-db/urdr:VERSION-headless` (and `headless` for the newest release): the same image without Studio, for servers that only answer clients and never serve `/studio/`. It is used the same way; its default command is the one above without `--studio`. Build it from the checkout with `docker build --target headless -t urdr:headless .`, which needs neither Node nor the schema validator.

To bind-mount a host folder instead of a volume, create it owned by uid 65532 with mode `0700`, or run the container as the folder's owner with `--user`: the server refuses a data directory that other accounts can write.

To build the image without a Rust toolchain, take the Linux binary from the release. In a checkout of the release's tag, with `curl` and `unzip` installed:

```sh
V=0.7.0
mkdir -p dist
curl -fsSL https://github.com/urdr-db/database/releases/download/v$V/urdr-$V-x86_64-unknown-linux-musl.tar.gz | tar -xz --strip-components=1 -C dist
scripts/fetch-studio.sh
docker build --build-arg URDR_BINARY=dist/urdr -t urdr:$V .
echo "URDR_IMAGE=urdr:$V" >> .env   # the compose file then uses it
```

Building everything from source takes the Linux binary and the Urðr Studio release named in `studio.lock` first. `scripts/fetch-studio.sh` downloads that release's zip from urdr-db/studio, checks it against the SHA-256 in `studio.lock` and unpacks it into `dist/studio` (decision `studio-repository`):

```sh
cargo build --release --locked -p urdr-server --target x86_64-unknown-linux-musl
scripts/fetch-studio.sh
docker build -t urdr .
```

To put a Studio from a Studio checkout on an image that is already built, without building the server, use the `Dockerfile` in urdr-db/studio ([running Studio](https://github.com/urdr-db/studio/blob/main/docs/running.md)).

## Data directory

| Path | Contents |
| --- | --- |
| `security/admin.scram` | The administrator's SCRAM credential (never the password) |
| `security/login-secret` | Keeps the fake login salts of unknown users stable |
| `security/initial-admin-password` | Only if the password was generated |
| `security/access.json` | Other users, their roles and grants (decision 47, `docs/security/permissions.md`) |
| `tls/server.crt`, `tls/server.key` | Only with `--self-signed` |
| `urdr.toml` | Optional configuration file (see below) |
| `databases/<name>/` | One directory per database, with its own page file and log (decision 38) |
| `backups/<name>/<id>/` | One directory per backup of a database (decision `database-backup`): `backup.json` and `database/`, a copy of the database directory |

`urdr init` creates the data directory and `security/` readable only by their owner. On Unix, `urdr serve` refuses to start if `security/` or any file in it can be read or written by another account, or if another account can write to the data directory, and says which `chmod` fixes it: whoever can change these files can make themselves administrator.

A database directory is named after the database, with capitals and any character other than `a`–`z`, `0`–`9`, `_`, `-` and inner `.` written as `%XX` (decision 39): `dict` stays `dict`, `Dict` becomes `%44ict`. That way names differing only in case never share a directory on macOS or Windows. Directories starting with `~` are unfinished creates or drops; the server removes them at start. Only one server may use a data directory at a time: `urdr serve` and `urdr upgrade` lock the file `databases/#lock` before they open a database, and a second one is refused with `the databases in … are already in use by another urdr server or upgrade`. The system releases the lock when the process ends, even in a crash, so the file may stay and needs no cleaning up. Two containers sharing a volume on one machine see each other's lock; on a network share it depends on the share's support for file locks.

Each request is one transaction: it is durable when the server answers, and a crash never leaves half of it behind. Disk errors and damaged files answer `urdr:STOR0001`.

A database that cannot be opened when the server starts, because its files are damaged or its disk is full, does not keep the server from starting. The log has an `ERROR` line with the reason, the other databases work as usual, and requests to this one answer `urdr:STOR0001`. Its files are left as they are. Once the cause is removed, the next request to it opens it again, at most every 30 seconds. If the files are damaged, drop the database and restore a backup under its name. A database that needs `urdr upgrade` still stops the start.

A database whose disk is full refuses changes with `urdr:STOR0001` and can still be read. Everything that was confirmed is safe. The log has one `ERROR` line with the free space it needs, and once that much is free, the next request opens the database again and it takes changes, without a restart. After any other disk error it also keeps answering reads, but it stays closed for changes until you have checked the disk and restarted the server, because it is not known what the disk kept. Work the server does by itself between requests, such as a checkpoint or building an index, is tried again if it fails, and logged as `WARN` once.

A client can also group steps into one transaction that stays open across requests (protocol 1.2, spec/protocol §4e): `Begin` opens it on a database, queries (update queries too), stores, retrievals and deletes name it, and `Commit` makes all of it durable at once, while `Rollback` throws it away. The server runs a transaction's steps one at a time in the order they arrive, and rolls back every transaction still open when its connection closes, or when it has been idle for five minutes (`[limits] transaction_idle_time`). The second transaction to write a document gets `urdr:TXN0001`, and its transaction is rolled back. The server's `Welcome` lists `XQUF30`, for update queries.

A document comes back as stored in the sense of architecture invariant 21: canonical-equal, with the XML declaration, comments, processing instructions, named entity references, CDATA sections and the document type declaration as written. Character references such as `&#233;` come back as the character, and whitespace inside tags and between top-level nodes may differ.

## Backups

A backup is a packed copy of one database's newest committed data, taken at one moment, kept in `backups/` in the data directory (decision `database-backup`). Anyone with `manage` on a database may back it up and list its backups, through the `BackupDatabase` request (spec/protocol §4c), the shell's `\backup`, the Rust client's `backup_database` or the TypeScript client's `backupDatabase`. Reads and writes go on while the copy is made (decision `copy-in-pieces`). Each backup gets an id such as `20261120T181900Z`, the UTC time it was taken.

Restoring creates a new database from a backup, under a name that must be free: a restore never replaces a database, so drop the database first to put a backup in its place. Restoring and deleting backups need the `admin` role. Grants are not part of a backup; whoever restores gets `manage` on the new database. A backup stays when its database is dropped, until it is deleted.

By default backups sit on the same disk as the databases, so they protect against mistakes, not against losing the disk. `--backups-folder` (or `folder` under `[backups]`) keeps them elsewhere, such as on a second disk or a mounted network share. The server can also back up by itself (decision `backup-schedule`): `every = "24h"` and `at = "03:00"` under `[backups]` back up every database each night at three, and `keep = 7` keeps the newest seven scheduled backups of each, deleting older scheduled ones; backups made by hand are never deleted. Each run is written to the diagnostic log, and counted on the metrics page. See [Backups and restore](guide/backups.md#scheduled-backups). Administrators can also copy a backup to another machine with `urdr backup DATABASE FOLDER` and bring it back with `urdr upload-backup FOLDER DATABASE` (decision `backup-transfer`; see [Copying a backup to another machine](guide/backups.md#copying-a-backup-to-another-machine)). A backup directory is complete once it has its id as its name; directories starting with `~` are unfinished and are removed at start. Each holds checksums of its files, which a restore compares first, and `urdr verify-backups` compares for all backups, also while the server runs (decision `backup-checksums`).

## Upgrading

Each database records the *data format* it is stored in, a number that a new build of Urdr raises whenever it changes how anything is stored (decision `format-upgrade`). A server whose build has a newer format than a database refuses to start, with `urdr:STOR0002` and a message saying to upgrade; one whose build is older than a database refuses too, saying a newer Urdr wrote it.

```sh
urdr upgrade --data-dir /srv/urdr --check   # which databases need it; changes nothing
urdr upgrade --data-dir /srv/urdr           # do it, with the server stopped
```

For each database in an older format, `urdr upgrade` first makes a backup in `backups/` (see Backups), then writes an upgraded copy and swaps it in, one format step at a time. It needs free disk space for one more copy of the largest database. If it is stopped or crashes, every database is still whole, in the old format or the new one, and running it again carries on. Databases already current are left alone. If something goes wrong after an upgrade, restore the backup with an Urdr of the earlier version.

Containers that start the server unattended can use `urdr serve --upgrade`, which does the same before it starts serving. Without the flag the server never changes a database's format by itself.

## Request log

The server logs every login attempt and every request of a Ratatoskr session, over TCP or WebSocket: when it came, the user and their address, what it asked for, a query's first 4 KB, how long it took and how it ended (decision `server-log`). It never logs a document's contents, a password or the value of a query's variables. It keeps the newest 10,000 entries in memory (`[log] keep`, `--log-keep`), which administrators read with `ReadServerLog` (spec/protocol §4d) or on Studio's Logs page, and loses them when it stops.

With `--log-file` or `[log] file`, the server also appends every entry to that file, one JSON object per line, as `ServerLogEntry` appears in the protocol's JSON mapping. A thread of its own writes it, so a slow disk does not slow requests. The file only grows, so rotate it by copying and then truncating it (logrotate's `copytruncate`); the server keeps appending at its end. If a write fails, the server says so once on standard error and goes on. Requests to the HTTP API are logged too, each as the protocol request that does the same (see [the HTTP API](http-api.md#logging-in)).

## Diagnostic log

Apart from the request log, the server writes what it does itself to standard error: the address it listens on, the settings it started with, how long opening the databases took, connections it could not accept, a request log file it could not write, and why it stopped (decision `diagnostic-log`). `systemd` and `docker logs` collect it as they collect any program's output.

By default each event is one line of text. `--log-format json` (or `format = "json"` under `[log]`) writes one JSON object per line instead, with `timestamp`, `level` and `message`, for collectors such as Loki or Elasticsearch. `--log-level` (or `level` under `[log]`) chooses the least severe events written: `error`, `warn`, `info` (the default), `debug` or `trace`. The line `urdr VERSION listening on ADDR` also goes to standard output.

## Metrics

The server counts, from its start (decision `server-metrics`):

| Metric | What it counts |
| --- | --- |
| `urdr_build_info{version}` | Always 1; the running version |
| `urdr_uptime_seconds` | Seconds since the server started |
| `urdr_connections_open{transport}`, `urdr_connections_total{transport}` | Connections open now and accepted so far, after the TLS handshake; `transport` is `ratatoskr` or `http` (HTTP API, Studio and WebSocket) |
| `urdr_requests_total{request,outcome}` | Ratatoskr requests and logins that ended, by request (`execute`, `store_document`, `login`, …) and outcome (`ok`, `error`, `cancelled`, `disconnected`) |
| `urdr_request_duration_seconds{request}` | How long they took, as a histogram |
| `urdr_http_requests_total{status}`, `urdr_http_request_duration_seconds` | HTTP API requests by status code, and how long they took |
| `urdr_database_size_bytes{database}` | Bytes each database's folder takes on disk |
| `urdr_database_log_bytes{database}` | Bytes of it that are the write-ahead log |
| `urdr_database_writable{database}` | 1 while the database takes changes; 0 after its disk was full or failed, or if it cannot be opened (the server's log says why) |
| `urdr_disk_free_bytes{folder}`, `urdr_disk_size_bytes{folder}` | Bytes the server can still write, and the size, of the disk that holds the `databases` and the `backups` |
| `process_resident_memory_bytes` | Memory the server uses now; on Linux only |
| `urdr_scheduled_backups_total{database,outcome}` | Scheduled backups by database and outcome (`ok`, `failed`); only with a backup schedule |
| `urdr_scheduled_backup_last_success_timestamp_seconds{database}` | When the last scheduled backup of each database succeeded, in seconds since 1970 |

Administrators see them in Studio, on the Logs page under Metrics, and any client can read them with `ReadMetrics` (spec/protocol §4d). To let Prometheus read them, start the server with `--metrics-listen 127.0.0.1:9187` (or `listen` under `[metrics]`). The server then answers `GET http://127.0.0.1:9187/metrics` in the Prometheus text format. That listener speaks plain HTTP and asks for no login, so it is off by default; give it an address only your monitoring can reach. The server warns at start if the address is not a loopback one. The page holds no query, document or user name, only database names. `ReadMetrics` gives the log size, the disks, the memory and whether a database takes changes from protocol 1.20.

```yaml
# prometheus.yml
scrape_configs:
  - job_name: urdr
    static_configs:
      - targets: ["127.0.0.1:9187"]
```

## Configuration file

`urdr serve` reads `urdr.toml` in the data directory if it exists, or the file named with `--config` (decision 72). Every setting in it has a command-line flag of the same meaning, and a flag given on the command line wins; a list given there, such as `--allow-folder`, replaces the file's list. Relative paths are relative to the file's folder. Unknown keys are refused, so a misspelled setting stops the server instead of being ignored. When a file is used, the server says which one on standard error.

```toml
listen = "0.0.0.0:7878"            # --listen
cert = "tls/server.crt"            # --cert
key = "tls/server.key"             # --key
timezone = "+01:00"                # --timezone; Z (UTC) by default

[limits]
query_memory = "2GiB"              # --max-query-memory; 0 for no limit
query_memory_total = "8GiB"        # --max-query-memory-total; half the machine's memory by default
result_size = "256MiB"             # --max-result-size; 0 for no limit
query_time = "5m"                  # --max-query-time; 0 for no limit
running_queries = 32               # --max-running-queries; 4 per core by default
query_cores = 0                    # --max-query-cores; 0: the machine's cores, up to 4
query_helper_threads = 8           # --max-query-helper-threads; 1 per core by default
connections = 512                  # --max-connections
connections_per_address = 64       # --max-connections-per-address
requests_per_connection = 64       # --max-requests-per-connection
upload_buffer = "512MiB"           # --max-upload-buffer
upload_timeout = "60s"             # --upload-timeout
document_size = "512MiB"           # --max-document-size; 0 for no limit
transaction_idle_time = "5m"       # --transaction-idle-time; at least 1s

[storage]
cache = "1GiB"                     # --cache-size; per database
document_cache = "256MiB"          # --document-cache; all databases together; 0 for none
disk_reserve = "256MiB"            # --disk-reserve; free disk space to leave; 0 for none

[indexes]
build_threads = 0                  # --index-build-threads; 0 for automatic

[sandbox]
folders = ["/srv/urdr/import"]     # --allow-folder
write_folders = []                 # --allow-folder-write
folder_roots = ["/srv/editions"]   # --allow-folder-root
hosts = ["*.example.org"]          # --allow-host
programs = []                      # --allow-program

[schemas]
hosts = ["tei-c.org"]              # --allow-schema-host; none by default
max_file_size = "32MiB"            # --max-schema-size

[studio]
dir = "/usr/share/urdr/studio"     # --studio; no Studio by default

[websocket]
origins = ["https://studio.example.org"]   # --allow-origin

[log]
file = "/var/log/urdr/requests.jsonl"      # --log-file; memory only by default
keep = 10000                               # --log-keep; entries kept in memory
```

`[schemas] hosts` lists the sites schemas may be downloaded from, with the same patterns as `[sandbox] hosts`, for every user who validates and with no grant needed (decision `schema-sources`); a schema is downloaded once over HTTPS, kept in `databases/#schemas` in the data directory and reused until an administrator refreshes it. Downloads never go to addresses inside the server's own network, even for a listed site, and redirects are checked the same way. See [Schemas on the web](guide/validation.md#schemas-on-the-web). `studio` names the folder of a built Urðr Studio, served under `/studio/`; the files are read when the server starts. `origins` lists the origins, `scheme://host[:port]` with nothing after it, whose web pages may connect over WebSocket besides the server's own. Sizes are bytes, or a string with `KiB`, `MiB` or `GiB`; times are seconds, or a string with `ms`, `s`, `m` (or `min`) or `h`. `build_threads` is how many threads building a full-text index or rebuilding a value index uses, the server's own included; `0` means as many as the machine runs at once, up to 8, and at most 64 may be asked for. The index is the same whatever the number. `keep` is how many of the newest log entries the server keeps in memory for `ReadServerLog`. `timezone` is the implicit timezone of queries, an offset such as `+01:00`, `-05:00` or `Z`: dates and times written without a timezone are taken to be in it, and `current-dateTime()` reports it (decision `implicit-timezone`). It is a fixed offset, so a server that should follow daylight saving needs it changed twice a year. A query sent over HTTP can ask for its own with `"timezone"`. The data directory itself is chosen with `--data-dir` only, since the file lives in it.

`cache` is how much memory each database may keep its pages in (decision `page-cache-size`). The memory is taken only as pages are read, so a small database uses little of it, but every large open database can grow to the full amount. A cache smaller than a database slows bulk loads most: each new document adds value-index entries all over the index, and an entry whose page is not in memory waits for the disk. At 100 MB of dictionary XML, a 128 MiB cache made the load take 92 s and 1 GiB took 56 s. Values below 512 KiB count as 512 KiB. While a database is compacted, its copy keeps up to 128 MiB of pages besides (or the cache size, if smaller).

`document_cache` is how much memory the server may keep read documents in between requests (decision `document-cache`). A query or a transformation that needs a whole document reads it from its stored chunks and builds its tree, which takes about as long as parsing the document's text; the trees of the documents read last are kept, so the next request for the same content, from any user who may read it, finds its tree ready. A stored 20 MB document costs a warm request 0.1 to 0.3 s less this way. One size for all databases together; the tree used longest ago goes first, and a tree takes roughly the document's stored size plus 64 bytes for each node. A document changed, renamed or stored again is read again, permissions are checked on every request as before, and nothing read inside an open transaction is kept. `0` keeps none.

`disk_reserve` is the free disk space the server leaves (decision `disk-reserve`), like the reserve tank of a car. While less is free, requests that add data fail with `urdr:STOR0001` and a message that says so: storing, updating, creating databases, collections and indexes, backups and restores. Nothing was changed, and the same request works again once there is room. Reading goes on, and so does all that makes room: deleting documents, dropping collections, indexes and databases, deleting backups, and compacting, which may use half of the reserve for its copy. Deleting documents makes room inside the database's file; compacting then gives it back to the disk. A document counts with what it takes on disk, four times its size for XML and twice for other files, so a large one is refused somewhat earlier. The log has one `WARN` line when the disk gets low, and one line when it has room again. If the backups folder is on another disk, backups look at that disk.

## Limits

| Limit | Default |
| --- | --- |
| Largest frame payload accepted | 16 MiB, and 64 KiB until login |
| Largest stored document, and HTTP body (`--max-document-size`) | 512 MiB |
| Time an open transaction may go unused (`--transaction-idle-time`) | 5 minutes |
| Time from connect to login | 30 s |
| Time a query may run (`--max-query-time`) | 5 minutes, or less if the client asks (decision `server-limits`) |
| Queries running at once, all users together (`--max-running-queries`) | 4 per processor core |
| Threads one query may use (`--max-query-cores`) | the machine's cores, up to 4 |
| Threads all queries together start beside their own (`--max-query-helper-threads`) | 1 per processor core |
| Free disk space left when data is added (`--disk-reserve`) | 256 MiB (decision `disk-reserve`) |
| Memory a query may hold (`--max-query-memory`) | 2 GiB |
| Memory all queries together may hold (`--max-query-memory-total`) | half the machine's or container's memory; 8 GiB where it cannot be read |
| Results a query may return (`--max-result-size`) | 256 MiB |
| Connections open at once (`--max-connections`) | 512 |
| Connections open at once from one address (`--max-connections-per-address`) | 64 |
| Requests in flight on one connection (`--max-requests-per-connection`) | 64 |
| Bytes one connection's unfinished uploads hold (`--max-upload-buffer`) | 512 MiB |
| Time an unfinished upload waits for its next piece (`--upload-timeout`) | 60 s |

Each limit is also a setting in `[limits]` of the configuration file, and `0` turns it off. Times are seconds, or a string with `ms`, `s`, `m` or `h` such as `"90s"` or `"5m"`. The server prints the limits it runs with when it starts.

A query may evaluate for at most `query_time`; a client can ask for less with `Execute.timeout_ms` (or `"timeout_ms"` over HTTP), never more. A query still evaluating when it runs out stops with `urdr:TIME0001`; the connection stays open. The limit covers evaluating the query, not sending the results: a client that reads slowly does not use up its own limit. `Cancel` stops a query the same way, with `urdr:CANC0001`, even one that has not produced a result yet. Transformations have the same limits. Raise `query_time` for long batch jobs, such as an update over a whole corpus. A query or transformation also stops when nobody waits for its answer any more: its client cancelled it or closed the connection, over HTTP too, or the server is stopping.

At most `running_queries` queries and transformations evaluate at once, from all connections and the HTTP API together. One more waits for its turn, and the wait counts against its time limit, so under heavy load a query can fail with `urdr:TIME0001` before it starts; its message says so. Queries that are steps of an open transaction never wait, since queries in line may be waiting for what the transaction holds. Sending results does not hold a turn. Every query may hold up to its memory limit, and all of them together at most `query_memory_total` (see below).

A query or transformation runs the turns of a long loop on up to `query_cores` threads (decision `query-cores`): the machine's cores, at most four, unless the setting says otherwise; `1` keeps every query on one thread. The result is the same bytes for every number. All queries together start at most `query_helper_threads` threads beside the one each runs on, one per processor core by default. A query that finds none free does not wait; it runs on the threads it has. Each thread counts memory as a query alone would, so a query on four threads can hold four times `query_memory`; what all threads of all queries hold together stays within `query_memory_total`. A streamed transformation runs on one thread.

A large document the server parses for a query is read on several threads too (decision `read-on-threads`): a file or a fetched document `doc()` asks for, and the source of a transformation, from half a megabyte up. Its threads count under the same two numbers, are never waited for, and are given back when the document is read; with `query_cores = 1` or `query_helper_threads = 0` every document is read on one thread. The document is the same either way. While it is read in parts the read holds more memory than on one thread (a 20 MB document on four threads peaked at 171 MB instead of 107 MB), and the query counts a quarter more for it while it is read (decision `query-memory-budget`).

Where the configuration names no `query_cores` (or 0), an administrator can set the number while the server runs: `\max-query-cores N` in the shell, `ManageLimits` in the protocol (from 1.17, decision `kept-limits`). It holds for every request that starts afterwards, and the server keeps it in `databases/#settings/limits.json` and reads it again when it starts. A number in the configuration holds over it and can only be changed there. `query_helper_threads` cannot be set this way.

The connection caps count connections on the server's port, whatever they carry: Ratatoskr, WebSocket or the HTTP API. A connection over either cap is closed straight away, before its TLS handshake, and the server writes a warning to its diagnostic log at most once a minute. An IPv6 address counts by its `/64` network. Behind a proxy every client has the proxy's address: raise or turn off `connections_per_address` there. A request beyond `requests_per_connection` fails with `urdr:LIMT0003` and the connection stays open.

A document, `Validate` or `DescribeSchema` text sent in pieces is held in memory until its last piece. Its first piece is refused with `urdr:PERM0001` when the user may not write (or read, to validate) in its collection, an upload that would take the connection's unfinished uploads over `upload_buffer` fails with `urdr:LIMT0004`, and one whose next piece takes longer than `upload_timeout` is dropped with `urdr:TIME0002`.

After five failed password logins from one address, on the Ratatoskr port or the HTTP API alike, the address waits before its next one: 1 second, doubling up to 60 seconds (`urdr:AUTH0004` on Ratatoskr, `429` over HTTP). See [authentication](security/authentication.md).

The memory and result-size limits apply to every query, and a client cannot raise them (decision 64). Sizes are given in bytes or with `KiB`, `MiB` or `GiB`; `0` turns a limit off. The memory limit counts what a query holds at once while it evaluates: the items it collects, such as a path result it must sort or a variable's value; the files it reads; and every XML tree it parses, at the tree's own size (decision `query-memory-budget`). That covers `doc()` and `collection()` of files and web addresses, `parse-xml`, `parse-xml-fragment`, `json-to-xml`, XML query variables, the text of all the request's variables, and the parameters and text source of a transformation. A tree takes about four to six times the size of its text (a TEI dictionary 4.6 times, a file of long text 3.5, one of many tiny records 6.4). While a document is being parsed, the query counts five times its text, a quarter more when it is read in parts, and the file itself. That is counted before the file is read, so a file whose tree cannot fit is refused without being read, with a message that says so. At the default 2 GiB, a query can read an XML file of about 280 MB. The count is an estimate: it is there to stop a runaway query before it takes the server's memory, not to measure it exactly. A query over it stops with `urdr:LIMT0001`.

`query_memory_total` is the memory all queries and transformations together may hold, counted the same way. Think of `query_memory` as the limit on one card and `query_memory_total` as the balance of the account all cards draw on: each query stays under its own limit, and together they cannot spend more than the account holds. By default it is half the memory the server may use: the machine's, or its container's limit when that is lower (Linux control groups). Where the server cannot read that (macOS and Windows), it is 8 GiB. The other half is left for the page caches, connections and the system. Documents of stored collections count here too, at the size of their trees, but take nothing of the last quarter: a query that holds too many puts some back and reads them again (decision `documents-put-back`). A query that needs memory while the others hold all of it stops at once with `urdr:LIMT0005`: the server is busy, not the query too large, so sending it again when fewer queries run may succeed, and nothing was changed. It does not wait, because a query that waits for memory holds what it has, and two such queries could wait for each other forever. The server prints both numbers when it starts, and warns if `query_memory_total` is smaller than `query_memory`.

The result-size limit counts the bytes of serialized results; the results sent before the limit stay sent, and the request ends with `urdr:LIMT0002`. All three leave the connection open.

Function calls in a query or a stylesheet may nest only as deeply as the stack of the thread that runs it allows: each nested call uses some of it, and a stack that overflows would end the whole server. The server's threads have 16 MiB, and the evaluator measures how much of it is in use at each call. How many levels that is depends on what the function does between being called and calling itself again: about 1,200 for a function that adds one to its own result, about 2,500 for one that builds an element around its own call, about 680 for one that calls itself inside a map and an array. A query that goes deeper, such as a function that calls itself without end, stops with `urdr:LIMT0002` and the message `function calls are nested too deeply`; `try`/`catch` does not catch it, and the connection stays open. A recursion over a long list, one level for each item, reaches the limit on long lists: `fold-left` or a `for` expression does the same work without nesting. See [how deep calls may nest](query/evaluation.md).

Results and retrieved documents are sent in frames of at most 256 KiB, or the client's own limit if smaller. Each connection queues at most 32 outgoing frames; a client that stops reading slows its own requests instead of filling the server's memory.

When the server ends a connection, for example after a frame over the size limit (`urdr:PROT0004`), it sends the error and `Goodbye`, closes its side, and then reads and discards what the client still sends for up to 2 s or 4 MiB. Closing a socket with unread data would reset the connection, and the client could lose the error before reading it.

## Sandbox

Queries reach nothing outside the database unless you open it (architecture invariant 15, see `docs/security/permissions.md`):

```sh
urdr serve --data-dir ./urdr-data \
  --allow-folder /srv/urdr/import \
  --allow-host '*.example.org' --allow-host api.example.org:8443 \
  --allow-program /usr/local/bin/convert-tei
```

Each flag is repeatable. Opening something is not enough on its own: a user also needs the `files`, `network` or `processes` grant (`\grant files to role importers` in the shell). The data directory and the TLS certificate and key are never reachable, and the server refuses to start if an allowed folder lies inside them, or if an allowed folder or program does not exist. At start the server prints how much is open on standard error.
