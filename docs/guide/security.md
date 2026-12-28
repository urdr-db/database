# Users, security and limits

## Logging in

Urdr logs users in with **SCRAM-SHA-256**, a challenge-and-response
method: the client proves it knows the password without sending it, and
the server stores only a derived credential, never the password. Over the
binary protocol the login is also tied to the TLS connection
(`SCRAM-SHA-256-PLUS`), so a man in the middle cannot relay it.

The server offers that tie at the start of a login. Up to 0.5.3, somebody
already in the middle of the connection could take the offer off the list,
and the login went on without the tie. Since 0.6.0 the client tells the
server when it saw no offer. A server that did make one then knows that
somebody interfered, and refuses the login with `urdr:AUTH0001`. Both the
server and the client need 0.6.0 for this, so update your programs too.
It concerns the `urdr` shell, the Rust client and the TypeScript client in
Node.js. A browser cannot tie a login to its connection at all.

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

## Encrypted connections

Every connection is encrypted with **TLS 1.3**, whichever client you use.
Client and server first agree on a secret key that only the two of them
know, as if they built a new lock together for each conversation. Future
**quantum computers** may be able to work out keys that are agreed in the
way that was usual until now. Somebody could therefore record traffic
today and read it years later. Urdr prevents that with a key agreement
designed to withstand quantum computers too (`X25519MLKEM768`, decision
`tls-library`).

You do not have to switch anything on, but both sides must know it. The
`urdr` shell and the Rust client do, and so do current browsers. A program
in Node.js, Python or another language does if the TLS library it uses is
recent enough, such as OpenSSL 3.5. Older clients still connect, with
the usual key agreement.

This is about what travels over the network. For files on disk see
[Keeping stored data private](production.md#keeping-stored-data-private).

## Login rate limits

Checking a password is deliberately slow (4096 rounds of PBKDF2), which
makes guessing expensive but could also be used to overload the server.
The HTTP API and the binary protocol count failed logins together, so
guessing on one does not reset the other:

| Limit | Value |
| --- | --- |
| Password checks running at once (HTTP API) | 4; a fifth waits up to 2 s, then gets `429 Too Many Requests` |
| Failures from one address before back-off | 5 |
| Back-off after that | 1 s, doubling each failure, up to 60 s |
| Back-off ends | after a successful login, or 15 quiet minutes |

These are fixed for now. While an address waits, the HTTP API answers
`429` and the binary protocol refuses the login with `urdr:AUTH0004`;
both say how long to wait. An IPv6 address counts by its `/64` network.
Logins with a token are not counted.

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

To see what you yourself may do, run `\whoami` in the shell: it prints
your user, your roles and every grant that applies to you. Any user may
run it (decision `own-privileges`).

Shell examples: `\grant read library to role readers`,
`\grant write library/letters to user ada`. Full table of what each operation
needs: [`docs/security/permissions.md`](../security/permissions.md).

## Library modules and stylesheets: code other people can change

A query that imports a library module runs the module's code with your
privileges. So a module loads only if everyone who may write to its
collection already holds every privilege you have; otherwise the import
fails with `err:XQST0059`. Stored XSLT stylesheets, the modules they
import or include and the packages they use follow the same rule. Keep
shared modules and stylesheets in collections that only equally or more
privileged users may write. Details:
[Library modules](modules.md#who-may-load-a-module).

## Sandbox: what queries can reach

By default a query can reach nothing outside the database: no files, no
network, no programs. To open something, **both** must be true:

1. The server opens it: `--allow-folder` (read only),
   `--allow-folder-write` (read and write), `--allow-host`,
   `--allow-program` (see [Configuration](configuration.md)), or an
   administrator opens a folder or host while the server runs (see
   [Opening folders and hosts while the server runs](#opening-folders-and-hosts-while-the-server-runs)).
2. The user holds the matching grant: `files`, `network` or `processes`.

The data directory and the TLS key are never reachable, and the server
refuses to start if an allowed folder lies inside them.

### Reading files in queries

With a folder opened and the `files` grant, queries read files in it by
`file:` URI:

```xquery
doc("file:///srv/tei/letters/1771-03-02.xml")//persName,
unparsed-text-lines("file:///srv/tei/lists/places.txt"),
json-doc("file:///srv/tei/config.json")?title
```

`doc`, `doc-available`, `unparsed-text`, `unparsed-text-lines`,
`unparsed-text-available` and `json-doc` all work this way, in queries
and in stylesheets. The URI may be computed by the query. The rules:

- Files are named with `file:` URIs only, such as
  `file:///srv/tei/a.xml` (on Windows, `file:///C:/tei/a.xml`). A path
  without a scheme, such as `/srv/tei/a.xml`, names a stored database
  (here `srv`), as it always has.
- The path is resolved first, `..` and symbolic links included, so a link
  inside an opened folder that points out of it is refused. The file is
  then opened from the opened folder down, one name at a time, following
  no link, so a link swapped in after the check cannot lead out either.
- Only plain files are read, never folders, devices or pipes.
- File contents count toward the query's memory limit, together with
  everything else the query holds: a file larger than the limit, or files
  that together go over it, stop the query with `urdr:LIMT0001`. An XML
  document counts at the size of its tree, about four to six times the
  file, and while it is read at about five times the file; a file whose
  tree would not fit is refused before it is read. It stays counted until
  the query ends; text is given back once the query lets go of it. All
  queries together also stay within `query_memory_total` (`urdr:LIMT0005`
  when it is used up).
- An XML file is read once per query: `doc` gives the same node each time.
  Its external entities and DTD are not read.
- A file that is missing, outside every opened folder, or that the user may
  not read gives the function's usual error (`FODC0002` for `doc`,
  `FOUT1170` for the text functions), and `doc-available` and
  `unparsed-text-available` answer `false`. The message says why.

### Folders as collections

A `file:` URI given to `collection` or `uri-collection` names a folder,
and the collection is the files in it (decision `folder-collections`):

```xquery
collection("file:///srv/tei/letters")//persName,
collection("file:///srv/tei/letters?select=1848-*.xml"),
uri-collection("file:///srv/tei/lists?select=*.txt") ! unparsed-text-lines(.),
count(collection("file:///srv/tei?select=*.xml;recurse=yes"))
```

- Without `select` the collection is the files named `*.xml`. `select`
  is a pattern for the file name: `*` is any run of characters, `?` is
  one character. Upper and lower case differ.
- `recurse=yes` also takes the files of the folders inside, at any
  depth. Files come in path order.
- Separate the two with `;`, or with `&`, which a query writes as
  `&amp;` inside a string.
- `collection` gives, for each file, the document `doc` gives for it,
  and fails with `FODC0002` if one of them is not XML. `uri-collection`
  only lists the files, as `file:` URIs.
- The same rules hold as for `doc`: the `files` grant, a folder inside
  an opened one, and every file counted toward the memory limit. A
  folder that is missing or not opened gives `FODC0002`.
- Symbolic links are left out, files and folders.
- Any other parameter is refused (`FODC0004`). If you bring a
  stylesheet that uses Saxon's `on-error`, `xinclude` or `parser`
  parameters, take them out first.
- A name without `file:` is a stored collection, as always. In a
  stylesheet stored in a database, write the whole `file:` URI: a
  relative reference such as `.?select=*.xml` resolves inside the
  database there.

This is how a stylesheet merges or converts a folder of files:

```xml
<xsl:merge-source for-each-source="uri-collection('file:///srv/tei/letters?select=*.xml')"
                  select="/TEI/text/body/div">
```

### Fetching from hosts in queries

With a host opened (`--allow-host`) and the `network` grant, the same
functions fetch `https:` addresses, and `http:` ones where the server
allows it:

```xquery
doc("https://data.example.org/letters/1771.xml")//persName,
json-doc("https://api.example.org/places?q=Bern")?results
```

Think of the host list as a guest list at a door. A name on it lets
queries in, but the doorman still checks where each guest really goes:

- **https: by default.** Plain `http:` can be read or changed by anyone on
  the way, so the server fetches it only from a host listed with the
  scheme, such as `--allow-host http://intranet:8080`. That entry opens
  plain `http:` to that one host and port, and never with `*.`.
- **Public addresses by default.** A host name resolves to one or more
  addresses, checked every time. With a pattern such as `*.example.org`,
  every address must be a public internet address, never `localhost`,
  `10.x`, `192.168.x` or another address inside the server's own network.
  So a name that someone points at an internal machine can't be used to
  probe it. A host listed exactly, such as `localhost:8983`, `10.0.0.5` or
  `solr.lan`, may resolve to an internal address: the administrator named
  it on purpose.
- **Every redirect is checked again**, as a new address against the same
  list, with up to 5 redirects.
- A fetch gives up after 30 seconds, or when the document grows past the
  query's memory limit (32 MiB without one). What it fetched counts toward
  that limit together with everything else the query holds.
- `https:` certificates are checked against the system's trusted roots.
- Failures give the same errors as for files (`FODC0002` for `doc`,
  `FOUT1170` for the text functions), with the reason in the message.

### Reading files with `file:`

The EXPath File functions (`file:exists`, `file:list`,
`file:read-text`, `file:read-binary` and their relatives; see
[Functions](functions.md#files-and-folders-file)) follow the same rules
as `doc` on a `file:` URI: the `files` grant, an opened folder, links
resolved, and only plain files read. They take native paths too, such
as `/srv/tei/a.xml`, which is what BaseX scripts use.

- Paths must be absolute: a relative one gives `file:is-relative`.
- `file:exists` answers `false` only for something missing inside an
  opened folder. Asked about anything outside, it fails with
  `file:io-error`, so a query cannot probe which files exist elsewhere.
- `file:list` leaves out a link that leads out of the opened folders,
  and lists a link that stays inside without going into it, so a link
  cannot make a listing go round in circles.
- Files read count toward the query's memory limit, as above.

### Writing files with `file:`

A folder opened with `--allow-folder` is read-only. To let queries write,
open a folder with `--allow-folder-write` (or `write_folders` under
`[sandbox]`); users still need the `files` grant. Think of a reading
room and a workshop: the reading room lets you look at everything but
take nothing home, the workshop is where you may build and throw away.
Keep the workshop small, such as an `export` folder, and never open a
folder for writing that holds anything the server or other programs
rely on.

Then `file:write`, `file:write-text`, `file:write-binary`, their
`file:append` twins, `file:create-dir`, `file:copy`, `file:move` and
`file:delete` work there:

```xquery
for $letter in collection("/edition/letters")
let $name := tokenize(document-uri($letter), "/")[last()]
return file:write("/srv/urdr/export/" || $name, $letter)
```

- **Writes happen at once**, as the query runs, the way BaseX and
  eXist-db do it. A query that fails halfway leaves the files it already
  wrote; there is no rollback for files.
- **No files from missing documents.** A query that holds many
  documents may put some back and read them again later
  ([Searching collections](collections.md#which-lookups-stay-fast)). If
  one cannot be read again, for example because somebody dropped its
  database meanwhile, the query ends with an error. Since 28 Dec 2026 it
  also writes, moves and deletes no more files from that moment on.
  Before, it could still replace a good file with one that lacked those
  documents.
- A query that writes files runs exactly once. (A query that uses a
  full-text search's best hits is otherwise sometimes run a second time
  with every hit; one that writes files gets every hit the first time.)
- The rules for reading hold too: the folder is resolved with its links,
  and the file is opened from the writable folder down without following
  any link, so a link cannot lead a write out of the folder. Deleting a
  link deletes the link, not what it points to.
- A folder opened for writing can be read as well, and a file may be
  copied from a read-only folder into a writable one, but nothing in a
  read-only folder can be changed, moved or deleted.
- The server's own folders (its data and security directories) are never
  writable, even inside a folder opened for writing, and neither is any
  folder holding them: a query cannot delete, move or replace one to
  reach the databases. Everything else in the writable folder stays
  writable.
- `file:write` serializes its items as `fn:serialize` does, with the
  same parameters (`map { 'method': 'json' }`), in UTF-8 unless the map
  names an `encoding`.

### Opening folders and hosts while the server runs

Administrators can open hosts and folders without restarting the server,
from the shell, the Rust and TypeScript clients (protocol 1.15). The
server keeps what they open, in `databases/#sandbox/openings.json` in the
data directory, and applies it at once, for every user.

- **Hosts** may be opened freely, with the same patterns as
  `--allow-host`: `\open-host '*.example.org'`, `\close-host
  '*.example.org'`. Addresses inside the server's own network stay
  refused unless the host is named exactly, as with `--allow-host`.
- **Folders** may be opened only under a *folder root*, which the server's
  configuration names: `--allow-folder-root /srv/editions` (or
  `folder_roots` under `[sandbox]`). Without one, no folder can be opened
  this way. Think of the root as the part of the disk the person who runs
  the server has set aside; administrators then choose, inside it, which
  folders queries see: `\open-folder /srv/editions/letters`, read only, or
  `\open-folder /srv/editions/export write` to let queries write there
  too. `\close-folder` closes one again. The folder must exist, and the
  data directory and the TLS files stay closed even under a root.
- Folders and hosts from the configuration are listed too, but only the
  configuration can close them (`urdr:PERM0001`).
- `\sandbox` lists what is open. Administrators see everything, the
  folder roots included; a user with the `files` grant sees the open
  folders, one with the `network` grant the open hosts, and other users
  see nothing.
- A kept folder that no longer exists, or no longer lies under a root
  because the configuration changed, is left out when the server starts.

Opening something is only half: users still need the `files` or
`network` grant to use it.

## Which web pages may connect

A web browser lets a page from any site open a WebSocket connection to
any server, and tells the server which site the page came from (the
`Origin` header). Think of a receptionist who checks which company a
caller is phoning from before putting them through. The server only
lets pages from its own address (`https://HOST:7878`, such as the Studio
it serves itself) connect, and answers every other site with `403`
(decision `websocket-origin`). That stops a stranger's page, opened in
your browser, from trying passwords against your server or reaching a
server only your machine can see, such as one on `localhost`.

To let pages of another site in, for example Studio run with
`npm run dev` or hosted elsewhere, list that site with `--allow-origin`
or `origins` under `[websocket]` in `urdr.toml` (default: none; see
[Configuration](configuration.md)). Programs that are not web pages,
such as the shell or the Rust and TypeScript clients run outside a
browser, send no origin and are not affected.

## Stored pages opened in a browser

Stored XML can be a web page: an XHTML document, or what a stylesheet
or a query with `?output=raw` makes. Such a page may hold scripts. If a
browser ran them from the server's own address, they could act as the
person logged in to Studio there. So every answer of the HTTP API
(`/v1`) carries two headers that tell the browser not to:
`X-Content-Type-Options: nosniff` (take the stated type at its word, do
not guess that text is a page) and `Content-Security-Policy: sandbox`
(show the page, but run nothing in it and treat it as coming from no
site). This is always on and has no setting. A page you want to serve to
readers with its scripts working belongs behind your own web server or
application, not opened straight from the API
([Running a server in production](production.md)).

Studio, as the server serves it under `/studio/`, runs under its own
policy: scripts only from Studio's own files, no `eval` and no inline
scripts, and no framing by other sites. The one extra it allows is
`'wasm-unsafe-eval'`, which lets Studio compile the WebAssembly module
it ships (the validators, transforms and XPath it runs in the browser).
That permission covers WebAssembly alone; the module still has to come
from Studio's own files, and it can do nothing a script of Studio could
not already do.

## The request log

The server writes down every login attempt and every request made over
its own protocol (the shell, Studio, the Rust and TypeScript clients):
when it came, the user and their address, what it asked for, the first
4 KB of a query, how long it took and how it ended (decision
`server-log`). It never writes down a document's contents, a password or
the value of a query's variables. Requests to the HTTP API are logged
too, each as the request that does the same (`POST /v1/query` as
`Execute`), marked `http` with its method, path and status code; a
failed HTTP login is logged with the name it gave. The health check
(`GET /v1/health`) is not logged.

It keeps the newest 10,000 entries in memory (`[log] keep` in
`urdr.toml`, or `--log-keep`, changes how many) and forgets them when it
stops. Only administrators (the built-in `admin` user and users with the
`admin` role) can read them, because the log shows every user's queries:
in Studio on the **Logs** page, or with `ReadServerLog` from the Rust
client (`read_server_log`) or the TypeScript client (`readServerLog`),
and in the shell with `\log` (the newest 20 entries), `\log N`,
`\log all` or `\log after ID`.

To keep the log, start the server with `--log-file FILE` or set `file`
under `[log]` in `urdr.toml` (default: memory only). The server then also
appends each entry to that file, one JSON object per line, from a thread
of its own so no request waits for the disk. The file only grows: rotate
it by copying and then truncating it (logrotate's `copytruncate`). If a
write fails, the server says so once on standard error and carries on.

## Query limits

| Limit | Default | Set with |
| --- | --- | --- |
| Memory one query may hold | 2 GiB | `--max-query-memory`, `[limits] query_memory` |
| Memory all queries together may hold | half the machine's or container's memory (8 GiB on macOS and Windows) | `--max-query-memory-total`, `[limits] query_memory_total` |
| Results one query may return | 256 MiB | `--max-result-size`, `[limits] result_size` |
| Time one query may run | 5 minutes | `--max-query-time`, `[limits] query_time` |
| Queries running at once, all users | 4 per processor core | `--max-running-queries`, `[limits] running_queries` |
| Threads one query may use | the machine's cores, up to 4 | `--max-query-cores`, `[limits] query_cores` |
| Threads all queries start beside their own | 1 per processor core | `--max-query-helper-threads`, `[limits] query_helper_threads` |

Clients cannot raise these limits; a client may ask for a shorter time
(`\timeout MS` in the shell). A query beyond the running cap waits for
its turn, and the wait counts against its time. The memory count is a
rough estimate, meant to stop a runaway query before it takes the server
down, not to bill exactly. It includes every XML document a query reads
or parses, at the size of its tree, and the XML a client sends as a
variable, so no user can make the server build trees that are not
counted. Together all queries stay within the total: a query that would
go over it fails with `urdr:LIMT0005` and may be sent again later (see
[Memory](configuration.md#memory)). Results already sent stay sent when the result
limit is hit. Either way the connection stays open.

For values to pick on your machine, see
[Recommended limits](production.md#recommended-limits).

### Changing the threads of a query while the server runs

One of these limits can be changed without a restart: the threads one
query may use. An administrator sets it from the shell, a client or
Studio:

```text
admin@localhost> \max-query-cores
a query may use 4 threads  the default: the machine's cores, up to 4 (at most 64 can be set)
admin@localhost> \max-query-cores 2
a query may use 2 threads  set by an administrator (default 4, at most 64)
admin@localhost> \max-query-cores default
a query may use 4 threads  the default: the machine's cores, up to 4 (at most 64 can be set)
```

- The number holds at once, for every query and transformation that
  starts afterwards. One already running keeps the number it started with.
- The server keeps the number, in `databases/#settings/limits.json` in the
  data directory, and uses it again after a restart.
- A number in `urdr.toml` (`[limits] query_cores`) or on the command line
  (`--max-query-cores`), other than 0, holds over it. While there is one,
  setting a number is refused (`urdr:PERM0001`), and the tools show both.
- Only administrators may read or set it: the `admin` user and users with
  the `admin` role.
- A request can still ask for fewer threads (`\cores N`, `cores` in the
  clients), never for more.

It cannot raise how much memory the server uses. The threads all queries
start together are capped by `query_helper_threads`, which only the
configuration sets; a larger number here only lets one query take more
of them (decision `kept-limits`).

## Connection limits

| Limit | Default | Set with |
| --- | --- | --- |
| Connections open at once | 512 | `--max-connections`, `[limits] connections` |
| Connections from one address | 64 | `--max-connections-per-address`, `[limits] connections_per_address` |
| Requests running on one connection | 64 | `--max-requests-per-connection`, `[limits] requests_per_connection` |
| Unfinished uploads on one connection | 512 MiB | `--max-upload-buffer`, `[limits] upload_buffer` |
| Wait between pieces of an upload | 60 s | `--upload-timeout`, `[limits] upload_timeout` |

A connection over the first two is closed straight away. Behind a reverse
proxy every client has the proxy's address, so raise the per-address
limit there or set it to `0`. Until a client has logged in, it may send
only small messages (64 KiB each).

## Data directory permissions

On Unix, `urdr serve` refuses to start if another account can read the
`security/` folder or write to the data directory, and prints the `chmod`
that fixes it: whoever can change those files can make themselves admin.
