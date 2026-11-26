# Users, roles and permissions

Work package P1-21, decisions 46, 47 and 49. Implemented in `urdr-security` (module `access`); the engine (`urdr-engine`) checks every operation against it.

## The model

- A **user** logs in with a password (see `authentication.md`).
- A **role** is a named set of grants. A user has any number of roles, and may do whatever any of them allows.
- A user can also hold **grants of their own**, outside any role. The engine gives one when a user creates a database (see below); an administrator can add or remove them too.
- A **grant** gives one privilege on one scope:

| Scope | Privileges |
| --- | --- |
| the server | `create-database`, `manage-users`, `files`, `network`, `processes` |
| a database | `read`, `write`, `manage` |
| a collection | `read`, `write`, `manage` |

`manage` includes `write`, which includes `read`. A grant on a database covers all its collections. A grant on a collection covers its sub-collections and their documents: `read` on `haller` also allows reading `haller/1750/12.xml`.

The built-in `admin` user has the built-in `admin` role, which allows everything. Neither can be dropped, renamed or changed through the server, so the server can never lock itself out. The administrator's password is set by `urdr init`.

## What each operation needs

| Operation | Needs |
| --- | --- |
| Create a database | `create-database` |
| Drop a database | `manage` on the database |
| Create or drop a collection | `manage` on the collection or above it |
| Store, replace or delete a document or binary resource | `write` on its collection or above |
| Fetch a document or binary resource | `read` on its collection or above |
| List a collection's documents and binary resources | `read` on the collection or above |
| List a database's collections | `manage` on the database, or `read` on at least one of its collections; only readable collections are listed |
| List databases | nothing; only databases whose collections the user could list are shown |
| Run a query with a context document | `read` on the document's collection or above |
| Import a stored library module (`import module`, `fn:load-xquery-module`) | `read` on the module's collection or above, and every user who may write to that collection must hold all of the caller's privileges (decision `module-imports`) |
| Run a stored XSLT stylesheet, or import, include or use one as a module or package (transformation request, `fn:transform`) | `read` on it, and every user who may write to its collection must hold all of the caller's privileges (decision `module-imports`, MOD-04) |
| Create, change or drop users and roles; grant and revoke | `manage-users`, plus what is handed out (see below) |
| Change your own password | nothing |
| From a query: read or write a file | `files`, and a folder the server opens (see Sandbox) |
| From a query: connect to a host | `network`, and a host the server opens |
| From a query: run a program | `processes`, and a program the server opens |

A refused operation fails with `urdr:PERM0001`. The permission is checked before the engine looks for the database, collection or document, so a refusal looks the same whether or not the thing exists: users cannot probe for names they may not read.

Things to know:

- `manage-users` is not a way to more privileges (decision 76). A user who has it may only hand out what they hold themselves: a grant they have (or a larger one on the same thing or above it), and a role whose every grant they have. Only administrators give the `admin` role. They may also only change the password of, or drop, a user whose every privilege they hold, since taking over a stronger account would be a way up too. Administrators may do all of this without limits. Taking privileges away (`revoke`, `remove_role`, `drop_role`) needs only `manage-users`.
- Whoever creates a database gets `manage` on it as a grant of their own (decision 49), unless they could manage it already. It is not added to any role, so other holders of the creator's roles get no access. An administrator can take it away with `revoke_user`.
- A library module runs with the privileges of whoever imports it, so code is the same kind of way up as an account (decision `module-imports`). A module loads only if every user who may write to its collection holds all of the importer's privileges (`AccessControl::writers_lacking`); the administrators hold everything, and the importer is not counted. The refusal is `err:XQST0059`, naming those users only to someone with `manage-users`. It is checked against current grants on every run, kept plans included. Stored XSLT stylesheets, their imported and included modules and their packages follow the same rule (MOD-04); a refused stylesheet is `urdr:PERM0001` when run directly, `err:XTSE0165` when imported or included, `err:XTSE3000` as a package and `err:FOXT0002` from `fn:transform`.
- Changes apply at once, also to users who are logged in: their next request is checked against the new grants.
- Dropping a database or collection also removes every grant on it, in roles and users' own grants alike, so a new one created later under the same name does not inherit them.

## Sandbox

A query works on the database only (architecture invariant 15). To reach outside it, two things are needed:

1. **A grant:** `files`, `network` or `processes` on the server, held by one of the user's roles or by the user.
2. **The server's allow-list:** the folders, hosts and programs the administrator opened to queries when starting the server (`urdr serve --allow-folder DIR --allow-folder-write DIR --allow-host PATTERN --allow-program PATH`, each repeatable; see `docs/server.md`), plus the hosts and folders administrators opened while it runs (`ManageSandbox`, protocol 1.15). Those folders must lie under a folder root of the configuration (`--allow-folder-root`); hosts need none. The additions are kept in `databases/#sandbox/openings.json` and checked again when the server starts.

Both are empty by default, so nothing outside the database is reachable, not even for `admin`. The server's own files (the data directory with the databases and `security/`, and the TLS certificate and key) are never reachable, even inside an allowed folder: a query that could read the raw files would bypass every permission. The server refuses to start if an allowed folder lies inside them.

How paths and hosts are compared (module `sandbox` in `urdr-security`):

- A file path must be absolute. It is resolved, following `..` and symbolic links, before it is compared, so a link inside an allowed folder cannot lead out of it. A file that does not exist yet (for writing) is resolved through its folder, which must exist.
- A host pattern is a name (`example.org`, only that host), `*.example.org` (any subdomain, not `example.org` itself) or either with `:PORT`. Case does not matter. The check is on the name the query asks for; a feature that follows redirects must check each new host.
- A program is matched by its resolved path.

Nothing in the query language uses these yet. `fn:doc` on `file:` URIs, `fn:unparsed-text`, an HTTP client and similar features must ask the sandbox (`Session::sandbox_file`, `sandbox_host`, `sandbox_program`) before they act, and use only the path it returns. A refusal is `urdr:PERM0001`.

Things to know: `files` lets a query write as well as read in the allowed folders, with the server's operating-system account. Open only folders meant for import and export, and run the server under an account that cannot reach more than it needs.

## Storage

Users, roles and grants are kept in `security/access.json` in the data directory (decision 47). The file holds SCRAM credentials, never passwords. Every change writes a new file next to it, flushes it to disk and renames it over the old one, so a crash leaves either the old or the new file, never half of one. The change takes effect only once the file is saved; if saving fails, the change is refused with `urdr:STOR0001` and nothing changes.

The file is created readable only by its owner. On Unix the server refuses to start if the `security/` directory or a file in it can be read or written by another account, or if another account can write to the data directory (see `docs/server.md`). A damaged `access.json` also stops the server from starting, rather than starting with fewer restrictions.

## Managing users

Over the network, with the messages in `spec/protocol` §4b (decision 48): the TypeScript client has `createUser`, `setPassword`, `createRole`, `addRole`, `grant`, `listUsers` and the rest. Embedded, through the engine API: `Session::create_user`, `create_role`, `add_role`, `grant`, `grant_user` and so on.

A new password never travels to the server. The client derives the SCRAM credential (salt, iteration count and two keys) and sends only that (decision 50); the server checks that the credential is well formed (at least 4096 iterations, a 16-byte salt or longer) but cannot see how long the password was, so the clients enforce the minimum of 8 characters. The administrator's own password is set by `urdr init` and cannot be changed this way.
