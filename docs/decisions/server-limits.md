# Server limits

Taken on 23 Nov 2026 by Martin, on the road to 1.0, to close the security report's findings M1 and M2 before Urdr is deployed in public.

The server enforces these limits by default. Each is a setting in `[limits]` of `urdr.toml` with a command-line flag of the same meaning, and 0 turns it off.

| Limit | Default | Setting | Over it |
| --- | --- | --- | --- |
| Time a query or transformation may run, waiting for its turn included | 5 minutes | `query_time` | `urdr:TIME0001` |
| Queries and transformations running at once, for all users | 4 per processor core | `running_queries` | waits for its turn |
| Threads one query or transformation runs its loops on (decision `query-cores`) | the machine's cores, up to 4 | `query_cores` | no more are started |
| Threads all queries together start beside their own | 1 per processor core | `query_helper_threads` | the query runs on the threads it has |
| Connections open at once | 512 | `connections` | closed before the TLS handshake |
| Connections open at once from one address (IPv6 by `/64`) | 64 | `connections_per_address` | closed before the TLS handshake |
| Requests in flight on one connection | 64 | `requests_per_connection` | `urdr:LIMT0003` |
| Bytes one connection's unfinished uploads hold | 512 MiB | `upload_buffer` | `urdr:LIMT0004` |
| Time an unfinished upload waits for its next piece | 60 s | `upload_timeout` | `urdr:TIME0002` |

An administrator can set `query_cores` while the server runs, where the configuration names no number (decision `kept-limits`, 28 Nov 2026); every other limit is changed only in the configuration.

A request can shorten the time limit with its own `timeout_ms`, never lengthen it. This updates decision 45, under which queries had no time limit unless the client set one. Queries in an open transaction do not wait for their turn, since queries in line may wait for locks the transaction holds. The turn covers evaluating and saving changes; sending results does not hold one, so a slow reader cannot block others.

Other options considered: a 1-hour or no default time limit (big batch jobs rarely hit it, but one runaway query ties up a thread that long), and generous (4096 connections, 256 per address and in flight) or strict (128, 16, 16, 64 MiB) caps. The balanced caps sit far above what the shell, Studio and the clients use, yet keep one address from filling the server. The cap on running queries goes beyond the agreed M2 fix: without it the per-connection caps do not bound the memory all queries take together, since each may hold up to its memory limit.

The cap was first 2 per processor core. Benchmarks before and after the limits (same day, 4 cores, 50 users without pauses, the dictionary lookups mixed) showed what it costs once more queries arrive than it lets run. Throughput rose about 5% and slow phrase searches got faster, but quick lookups waited behind slow ones: their p95 rose about 40% (92 to 130 ms). With 4 per core it rose about 25%, and with no cap it matched the old server. Martin chose 4 per core. That halves the cost to the quick lookups, which are most of a dictionary site's traffic, and still bounds memory and threads. Below the cap, for example 8 users on 4 cores, nothing changes. Other options were 2 per core (the tightest bound) and no cap by default (no cost, but then only the connection caps bound a flood of heavy queries).

Uploads sent in pieces are also refused at their first piece when the user may not write (or, for validation, read) in the collection, so a user without grants cannot make the server hold anything. Failed password logins back off per address on the Ratatoskr port as on the HTTP API, sharing one count (security report M3), and frames before login keep to the 64 KiB handshake limit (L1).
