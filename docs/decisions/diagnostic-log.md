# The server writes a diagnostic log to standard error

Taken on 22 Nov 2026, for production readiness (work package PR-02).

Besides the request log (decision `server-log`), `urdr serve` writes its
own events, such as starting, opening the databases, the listen address,
failures to accept connections or to write the request log file, to
standard error, where `systemd` and container runtimes collect them. It
uses the `tracing` crate, so lower crates can add events later without
depending on the server.

Each event is one line of text by default, for people reading a terminal
or `docker logs`. `--log-format json` (`[log] format = "json"`) writes one
JSON object per line instead, for log collectors. `--log-level`
(`[log] level`) keeps events at that level or more severe: `error`,
`warn`, `info` (the default), `debug` or `trace`.

Chosen over JSON only (tiring to read directly) and text only (log
collectors would have to parse free text, which breaks when the wording
changes). The line `urdr VERSION listening on ADDR` still also goes to
standard output, where scripts look for the port.
