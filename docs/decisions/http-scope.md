# What the HTTP API covers

Taken on 23 Nov 2026 by Martin, after an audit of what can be done without Urðr Studio.

The HTTP API stays a data API (decision 75): documents, collections, queries, stylesheets, validation and transactions. Three additions come next:

- **Raw query output.** A query can ask for its results serialized as the query itself says (`declare option output:method`, for example `html` or `text`), with the matching media type, instead of the JSON array or the wrapped XML. It is opt-in, so an existing request still gets JSON by default.
- **Logging.** HTTP API requests are written to the request log like Ratatoskr requests (decision `server-log`).
- **A health check.** An unauthenticated route that says whether the server is up, for containers and load balancers, and reveals nothing else.

Administration (users, roles, grants, backups, indexes, compaction, the log and metrics) stays in the shell and the clients. Chosen over adding admin routes to HTTP, which would duplicate the shell and widen what an attacker who reaches the port can try, and over leaving HTTP as it is, which keeps queries from serving pages or files and leaves HTTP calls out of the audit trail.

How the three were built, chosen with Martin on 23 Nov 2026:

- Raw output is asked for with `POST /v1/query?output=raw`, beside the `json` and `arrays` switches, rather than with a field in the body or with `Accept` (where `*/*` already means JSON). The answer carries `nosniff` and a `sandbox` content security policy.
- An HTTP request's log entry names the Ratatoskr request that does the same (`POST /v1/query` is `Execute`) and adds `transport`, `http_method`, `http_path` and `http_status` (protocol 1.13), so every client that shows the log shows HTTP requests without change. Chosen over entries with no request type, which every client would have to learn to show, and over writing HTTP requests to the log file only. HTTP requests are counted in the metrics by status only, as before.
- The health check is `GET /v1/health`, under the API's version prefix like every other route. It is neither logged nor counted, since load balancers ask every few seconds and would push real entries out of the log.
