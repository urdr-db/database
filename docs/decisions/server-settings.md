# Administrators read the server's settings through the protocol

Taken on 23 Nov 2026 by Martin, after an audit of what Urðr Studio can do on its own.

A new Ratatoskr request lets administrators (the built-in `admin` user and users with the `admin` role) read the settings the server runs with, read-only: limits, cache size, timezone, sandbox folders, hosts and programs, schema sites, WebSocket origins, and whether Studio, the request log file and the metrics listener are on. Anyone else gets `urdr:PERM0001`. It never returns passwords, keys, credentials or the contents of `security/`. Settings cannot be changed through it; `urdr.toml` and the command line stay the only way.

Under decision `tool-parity` it reaches the shell (`\settings`) and `urdr-client` in the same package, and Studio shows it on its Admin page (now called Settings). The request is a wire protocol change and needs the maintainer's review. Chosen over not exposing settings, which leaves people unable to see why a limit or the sandbox refused a query.

Updated on 28 Nov 2026 by decision `kept-limits`: one setting, the threads one query may use, can be set by administrators while the server runs. Everything else is still changed only in `urdr.toml` and on the command line.
