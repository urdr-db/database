# Production limits: a profile in the guide, defaults unchanged

Taken on 24 Nov 2026 by Martin, after the security review of 24 Nov
(pull request #442).

**Updated on 28 Nov 2026 by decision `query-memory-budget`:** the default
`query_memory` is now 2 GiB, and all queries together are bounded by
`query_memory_total` (half the machine's memory by default) instead of
`running_queries` x `query_memory`. The guide's profiles follow it.

The server binary keeps the defaults of decision `server-limits`:
queries and transformations running at once 4 per core, 1 GiB of memory
per query (decision 64), 5 minutes per query, 64 connections per address
and 512 MiB of unfinished uploads per connection.

The user guide's page "Running a server in production"
(`docs/guide/production.md`) recommends tighter values for a public
server, sized so the worst case fits in half the machine's memory
(`running_queries` x `query_memory`). For an 8-core server with 64 GB:

| Setting | Recommended | Default |
| --- | --- | --- |
| `running_queries` | 32 (4 per core) | 4 per core |
| `query_memory` | 1 GiB | 1 GiB |
| `query_time` | 1 minute | 5 minutes |
| `connections_per_address` | 32 | 64 |
| `upload_buffer` | 256 MiB | 512 MiB |
| `[storage] cache` | 2 GiB per database | 1 GiB per database |

So 32 queries at 1 GiB each make a 32 GiB worst case for queries. The
guide gives matching profiles for small (2 cores, 4 GB) and medium
(4 cores, 16 GB) machines.

Other option considered: lower the binary's defaults to the profile, so a
server started with no configuration is safe on the public internet. It
was not taken because the defaults suit a single team's or a laptop's
server, and a one-minute limit would stop long update jobs; anyone
deploying in public is pointed to the guide. The 1.0 blocker list notes
that the defaults still allow about 32 GiB of upload buffering from one
address (64 connections x 512 MiB).
