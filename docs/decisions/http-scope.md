# What the HTTP API covers

Taken on 23 Nov 2026 by Martin, after an audit of what can be done without Urðr Studio.

The HTTP API stays a data API (decision 75): documents, collections, queries, stylesheets, validation and transactions. Three additions come next:

- **Raw query output.** A query can ask for its results serialized as the query itself says (`declare option output:method`, for example `html` or `text`), with the matching media type, instead of the JSON array or the wrapped XML. It is opt-in, so an existing request still gets JSON by default.
- **Logging.** HTTP API requests are written to the request log like Ratatoskr requests (decision `server-log`).
- **A health check.** An unauthenticated route that says whether the server is up, for containers and load balancers, and reveals nothing else.

Administration (users, roles, grants, backups, indexes, compaction, the log and metrics) stays in the shell and the clients. Chosen over adding admin routes to HTTP, which would duplicate the shell and widen what an attacker who reaches the port can try, and over leaving HTTP as it is, which keeps queries from serving pages or files and leaves HTTP calls out of the audit trail.
