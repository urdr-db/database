# The server counts requests and serves them to Prometheus on request

Taken on 22 Nov 2026, for production readiness (work package PR-03).

The server counts connections, Ratatoskr requests and logins by kind and
outcome with their durations, HTTP API requests by status with their
durations, and each database's size on disk. Administrators read them
with `ReadMetrics` (spec/protocol §4d, protocol 1.3), which Studio's Logs
page shows under Metrics. With
`--metrics-listen ADDR` (`[metrics] listen`) the server also answers
`GET /metrics` on that address in the Prometheus text format, in plain
HTTP and without a login. It is off by default, and the server warns at
start when the address is not a loopback one.

The page holds no query text, document or user name; it names databases
as their folders are named in the data directory.

Chosen over serving the page on the main port behind a login, which would
need a new grant for the monitoring user and a certificate Prometheus
trusts, and over showing metrics only in Studio, which gives no history
or alerts. Martin asked for both Studio and an opt-in Prometheus page.

## 23 Dec 2026: health for signed-in administrators too

The page for Prometheus had gained the free disk space, each database's
log size, whether it takes changes, and the memory in use. Martin approved
giving the same values in `ReadMetrics` (protocol 1.20), so that Studio,
the shell and the clients show them behind the login and the `admin` role.
Chosen over leaving them to Prometheus, where only people who run a
monitoring tool would see a disk fill up, and over letting Studio read
that page, which has no login and no TLS. The new fields say when a value
is unknown, so an older server's answer is not mistaken for a full disk.
