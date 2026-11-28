# Administrators set the threads of a query while the server runs

Taken on 28 Nov 2026 by Martin, from a card with three options, after Studio got a picker for the threads of one tab (decision `query-cores`): "we also want global settings that would allow setting how much is max for the running db".

The most threads one query or transformation may use (`[limits] query_cores`, `--max-query-cores`) can be set by an administrator while the server runs. Martin chose **"Saved by the server, urdr.toml wins"**:

- **Who.** Administrators only: the built-in `admin` user and users with the `admin` role. Anyone else gets `urdr:PERM0001`, for reading the number as for setting it.
- **What holds.** A number the configuration names (other than 0) holds, and only the configuration can change it; while there is one, setting a number fails with `urdr:PERM0001`. Where the configuration names none, the administrator's number holds. Where there is none either, the default does: the machine's cores, at most four.
- **When.** At once, for every request that starts afterwards. A request already running keeps the number it started with.
- **Kept.** The server writes the number to `databases/#settings/limits.json` (written under a temporary name and renamed into place) and reads it again when it starts. If it cannot be saved, nothing changes (`urdr:STOR0001`). A number out of range in the file is left out. An administrator can forget the number, also while the configuration's holds.
- **Range.** 1 to 64, as in the configuration. More is `urdr:RES0003`.
- **Only this limit.** The count of threads for all queries together (`query_helper_threads`) stays with the configuration, because it decides how much all queries can hold in memory together: (`running_queries` + `query_helper_threads`) x `query_memory`. So an administrator's number cannot raise the server's memory use, only how many of those threads one query may take. (Since decision `query-memory-budget`, what all queries hold together is bounded by `query_memory_total` as well.)

It is a new request in the wire protocol, `ManageLimits`, answered with `LimitsState` (protocol 1.17), and under decision `tool-parity` it reaches every tool: `\max-query-cores [N|default]` in the shell, `limits`, `set_query_cores` and `forget_query_cores` in the Rust client, `limits`, `setQueryCores` and `forgetQueryCores` in the TypeScript client. Studio's Settings page follows in a Studio-only pull request. The HTTP API has no administration (decision `http-scope`).

This updates decision `server-settings`, which said settings cannot be changed through the protocol: this one can. Everything else stays in `urdr.toml` and on the command line.

## Options not taken

- **Until the next restart.** The change would hold at once and the configuration's number would be back after a restart. Smallest to build, but a server in Docker would forget it without a word.
- **Show only.** Studio would show the number and change nothing, as decision `server-settings` had it. Nothing new could be changed over the network, but no change without a restart either.

## Risks

- A stolen administrator's password can now also change this limit. It can already manage users and restore backups, and the limit cannot raise memory use, so this adds little.
- Two places can hold a number. The rule is one line (the configuration's wins) and every tool shows both numbers and which holds.
- A larger number lets one query take more of the threads all queries share; other queries then find fewer free and run on the threads they have. Results do not change.
