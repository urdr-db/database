# No new standard access methods before 1.0

Taken on 23 Nov 2026 by Martin, after an audit of what can be done without Urðr Studio.

Until 1.0, Urdr is reached through the shell and the other `urdr` commands, the HTTP API (decision 75, with the additions of decision `http-scope`), the Ratatoskr protocol and the Rust and TypeScript clients. No WebDAV, XQJ, XML:DB API or new language client is added before then.

WebDAV, a packaged Python client and XQJ for Java were considered. WebDAV would let XML editors such as oXygen open the database as a folder, but it is the largest new server surface; the others add little while the HTTP API already works from any language. Revisit after 1.0, once the HTTP API is stable.
