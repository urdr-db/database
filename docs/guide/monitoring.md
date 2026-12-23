# Monitoring a server

Once a server runs unattended, you want to know two things: what it did
(a **log**) and how busy and healthy it is (**metrics**, numbers counted
over time). Urdr gives you both.

## The server's own log

Besides the [request log](security.md#the-request-log), which records
each user's logins and requests, the server writes its own events to
**standard error**: starting, the configuration file it read, opening
the databases and how long that took, the address it listens on,
failures to accept a connection or to write the request log, and
shutting down (decision `diagnostic-log`). Standard error is where
`systemd`, `docker logs` and other container tools collect output, so you
need no extra file.

| Flag | `urdr.toml` key | Default | Values |
| --- | --- | --- | --- |
| `--log-format FORMAT` | `[log] format` | `text` | `text`: one readable line per event. `json`: one JSON object per line, for log collectors that would otherwise have to parse free text. |
| `--log-level LEVEL` | `[log] level` | `info` | `error`, `warn`, `info`, `debug` or `trace`. Each level keeps its own events and all more severe ones, so `warn` shows warnings and errors only. |

The line `urdr VERSION listening on ADDR` also still goes to standard
output, where scripts look for the port.

## Metrics

The server counts, from the moment it starts:

- client connections open now and accepted so far, by transport
  (`ratatoskr` for Urdr's own protocol, which the shell, Studio and the
  clients speak, or `http` for the HTTP API);
- requests and logins over its own protocol, by kind and outcome, with
  how long they took;
- HTTP API requests by status code, with how long they took;
- the size on disk of each database, how much of it is its log, and
  whether the database takes changes;
- the free space and size of the disks with the databases and the
  backups, and, on Linux, the memory the server uses;
- its version and how long it has been running.

The counts hold no query text, document content or user name; databases
are named as their folders are (decision `server-metrics`).

**In Studio:** administrators see them on the **Logs** page under
**Metrics**. Home also warns them when a disk has less than a tenth free
or a database takes no changes. The TypeScript client reads them with `readMetrics()`
(protocol 1.3), the Rust client with `read_metrics()`, and the shell
shows them with `\metrics`. Disks, memory, log sizes and whether a
database takes changes need protocol 1.20 on both ends; from an older
server they are missing, not zero.

**For Prometheus:** Prometheus is a widely used monitoring system that
asks servers for numbers every few seconds, keeps their history, draws
graphs and raises alerts. Start the server with `--metrics-listen ADDR`
(`[metrics] listen` in `urdr.toml`; default: off) and it also answers
`GET http://ADDR/metrics` in Prometheus's text format.

```toml
[metrics]
listen = "127.0.0.1:9187"
```

That address speaks **plain HTTP and asks for no login**, so Prometheus
needs no certificate or user. The price is that anyone who can reach it
can read the numbers, so choose an address only your monitoring can
reach, such as `127.0.0.1` on the same machine. The server warns at
start when the address is not a loopback one.

| Metric | Kind | Labels |
| --- | --- | --- |
| `urdr_build_info` | gauge | `version` |
| `urdr_uptime_seconds` | gauge | |
| `urdr_connections_open` | gauge | `transport` |
| `urdr_connections_total` | counter | `transport` |
| `urdr_requests_total` | counter | `request`, `outcome` |
| `urdr_request_duration_seconds` | histogram | `request` |
| `urdr_http_requests_total` | counter | `status` |
| `urdr_http_request_duration_seconds` | histogram | |
| `urdr_database_size_bytes` | gauge | `database` |
| `urdr_database_log_bytes` | gauge | `database` |
| `urdr_database_writable` | gauge | `database` |
| `urdr_disk_free_bytes`, `urdr_disk_size_bytes` | gauge | `folder` |
| `process_resident_memory_bytes` | gauge | |
| `urdr_scheduled_backups_total` | counter | `database`, `outcome` |
| `urdr_scheduled_backup_last_success_timestamp_seconds` | gauge | `database` |

The most useful alerts are about the disk. A database whose disk is full
refuses changes until there is room again, so ask to be told before that,
and also when a database takes no changes for any reason:

```yaml
- alert: UrdrDiskAlmostFull
  expr: urdr_disk_free_bytes / urdr_disk_size_bytes < 0.1
- alert: UrdrDatabaseNotWritable
  expr: urdr_database_writable == 0
```

`folder` is `databases` or `backups`; when both are on one disk, both
lines give the same numbers. The size of the log is part of the size of
the database. It grows while changes come in and shrinks at the next
checkpoint, so one that only grows is worth a look at the server's log.
The memory is given on Linux, which includes the Docker image.

With a [backup schedule](backups.md#scheduled-backups), alert when a
backup fails, or when none succeeded for longer than the schedule's
interval:

```yaml
# Prometheus alerting rule: no good backup for more than a day and a bit.
- alert: UrdrBackupMissing
  expr: time() - urdr_scheduled_backup_last_success_timestamp_seconds > 26 * 3600
```

The timestamp starts once the first scheduled backup succeeded after a
start; `urdr_scheduled_backups_total{outcome="failed"}` counts the
failures.

## Is the server up?

A container platform or a load balancer in front of Urdr asks a server
every few seconds whether it is still answering, and stops sending users
to one that is not: a **health check**. Ask `GET /v1/health` on the
server's port; it answers `200` with `{"status": "ok"}` while the server
is up. It needs no login and tells nothing else, so it is safe to leave
open, and it is neither written to the request log nor counted in the
metrics, so frequent checks do not crowd them out
([HTTP API](../http-api.md#health-check)).

```sh
curl --cacert urdr-data/tls/server.crt https://localhost:7878/v1/health
```

Settings: [Configuration reference](configuration.md).
