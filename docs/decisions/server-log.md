# The server keeps a request log that clients read with `ReadServerLog`

Taken on 21 Nov 2026, for work package ST-07.

The server writes an entry for every login attempt and every request of a
Ratatoskr session, over TCP or WebSocket, and every HTTP API request, to a
log kept in memory: the
newest 10,000 entries, gone when the server stops. An entry holds when the
request arrived, the session, the user and the client's IP address, the
request and what it named (database, path, and a user, role, privilege,
index or backup in words), the first 4 KB of a query's text, how long it
took and how it ended, with the error if it failed. It never holds a
document's bytes, a credential or the value of an external variable.

Only administrators, the built-in `admin` user and users with the `admin`
role, read it, with `ReadServerLog`: the log shows every user's queries,
which a user who manages users should not see for that reason alone. A
client asks for the entries after the last id it has, so it can poll; a
successful `ReadServerLog` is not logged, so polling leaves the log alone,
but a refused one is. Studio shows it on the Logs page beside its own
request log.

An administrator may also have the server append every entry to a file
(`--log-file`, or `file` under `[log]` in `urdr.toml`), one JSON object
per line, written by a thread of its own so that no request waits on the
disk. The file is only appended to, so it can be rotated by copying and
truncating it.

Chosen, with the maintainer, over `MANAGE_USERS` for reading it and over a
log kept only in memory. A database was not used to keep it, since that
would turn every read-only query into a write.

HTTP API requests (added on 21 Nov 2026, chosen by Martin) go to the same
log, as the Ratatoskr request that does the same, plus two fields: the
method and route, and the status of the answer. One log keeps one place to
look, and a reader can find every store or every query whichever way the
client connected. Chosen over logging only the route as text, which loses
that, and over a separate HTTP log with its own read request, which means
two places to look and twice the protocol. The shell reads the log with `\log`.
