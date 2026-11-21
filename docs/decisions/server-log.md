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

Clients read it with `ReadServerLog`, which needs `MANAGE_USERS`: a user who
may change every grant can already reach everything the log describes. A
client asks for the entries after the last id it has, so it can poll; a
successful `ReadServerLog` is not logged, so polling leaves the log alone,
but a refused one is. Studio shows it on the Logs page beside its own
request log.

Chosen over writing lines to the server's standard error, which a browser
cannot read and which would need log rotation, and over keeping the log in
a database, which would turn every read-only query into a write.

HTTP API requests (added on 21 Nov 2026, chosen by Martin) go to the same
log, as the Ratatoskr request that does the same, plus two fields: the
method and route, and the status of the answer. One log keeps one place to
look, and a reader can find every store or every query whichever way the
client connected. Chosen over logging only the route as text, which loses
that, and over a separate HTTP log with its own read request, which means
two places to look and twice the protocol.
