# Users, security and limits

## Logging in

Urdr logs users in with **SCRAM-SHA-256**, a challenge-and-response
method: the client proves it knows the password without sending it, and
the server stores only a derived credential, never the password. Over the
binary protocol the login is also tied to the TLS connection
(`SCRAM-SHA-256-PLUS`), so a man in the middle cannot relay it.

The **HTTP API** cannot run that exchange, so it takes HTTP Basic
authentication (the password, protected by TLS). A client that makes many
requests should trade its password for a **token**: `POST /v1/tokens`
returns one valid for **1 hour**, sent as `Authorization: Bearer …`. A user
holds at most **20** tokens. Tokens end on restart, on
`DELETE /v1/tokens/current`, on a password change, or when the user is
dropped.

Unknown users and wrong passwords get the same answer, in the same time,
so nobody can find out which user names exist.

Full detail: [`docs/security/authentication.md`](../security/authentication.md).

## Login rate limits

Checking a password is deliberately slow (4096 rounds of PBKDF2), which
makes guessing expensive but could also be used to overload the server.
On the HTTP API:

| Limit | Value |
| --- | --- |
| Password checks running at once | 4; a fifth waits up to 2 s, then gets `429 Too Many Requests` |
| Failures from one address before back-off | 5 |
| Back-off after that | 1 s, doubling each failure, up to 60 s |
| Back-off ends | after a successful login, or 15 quiet minutes |

These are fixed for now. The binary protocol's SCRAM login has no back-off
yet (security baseline finding M3).

## Users, roles and grants

- A **user** logs in with a password.
- A **role** is a named set of grants; a user can have several.
- A **grant** is one privilege on one scope:

| Scope | Privileges |
| --- | --- |
| server | `create-database`, `manage-users`, `files`, `network`, `processes` |
| database or collection | `read`, `write`, `manage` (each includes the one before) |

A grant on a collection covers its sub-collections. Whoever creates a
database gets `manage` on it. `manage-users` can only hand out what its
holder has, so it is not a back door to more power. The built-in `admin`
user and role can do everything and cannot be dropped. Changes apply at
once, also to users already logged in.

Shell examples: `\grant read library to role readers`,
`\grant write library/letters to user ada`. Full table of what each operation
needs: [`docs/security/permissions.md`](../security/permissions.md).

## Sandbox: what queries can reach

By default a query can reach nothing outside the database: no files, no
network, no programs. To open something, **both** must be true:

1. The server opens it: `--allow-folder`, `--allow-host`,
   `--allow-program` (see [Configuration](configuration.md)).
2. The user holds the matching grant: `files`, `network` or `processes`.

The data directory and the TLS key are never reachable, and the server
refuses to start if an allowed folder lies inside them.

## Query limits

| Limit | Default | Set with |
| --- | --- | --- |
| Memory one query may hold | 1 GiB | `--max-query-memory`, `[limits] query_memory` |
| Results one query may return | 256 MiB | `--max-result-size`, `[limits] result_size` |
| Time one query may run | none | the client, per query (`\timeout MS`) |

Clients cannot raise the memory and result limits. The memory count is a
rough estimate, meant to stop a runaway query before it takes the server
down, not to bill exactly. Results already sent stay sent when the result
limit is hit. Either way the connection stays open.

## Data directory permissions

On Unix, `urdr serve` refuses to start if another account can read the
`security/` folder or write to the data directory, and prints the `chmod`
that fixes it: whoever can change those files can make themselves admin.
