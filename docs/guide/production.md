# Running a server in production

This page is for the step from "it runs on my laptop" to "other people
use it every day": how much memory and how many queries to allow on your
machine, and how to get a certificate that browsers trust. Every setting
named here is described in the [configuration reference](configuration.md);
what each limit does when it is reached is in
[Users, security and limits](security.md#query-limits).

## Recommended limits

### Why limits matter

A limit is a promise about the worst case. Without one, a single query
that builds a huge result, or a script that opens hundreds of connections,
can take all of the machine's memory, and then the operating system stops
the server for everyone. With limits, that one query fails with an error
and everyone else carries on. Think of the fuses in a house: each circuit
may draw only so much, so a faulty kettle trips its own fuse instead of
burning the wiring.

The limits are not a reservation. A server allowed 32 GiB for queries
uses only what its queries actually hold, usually far less. The numbers
below are chosen so that even the worst case, every allowed query holding
its whole allowance at once, still fits in memory.

### Where the memory goes

Urdr's memory use adds up from a few parts. Each has its own setting
under `[limits]` or `[storage]` in `urdr.toml`:

| Part | Worst case | Setting |
| --- | --- | --- |
| Queries running at once | `query_memory_total` (half the machine's memory by default); each query at most `query_memory` | `[limits]` |
| Page cache of each open database | `cache` per database, filled only as pages are read | `[storage] cache` |
| Uploads arriving in pieces | `upload_buffer` per connection, and only for users who may write | `[limits]` |
| A document being stored | its size; at most `document_size` | `[limits]` |
| Documents kept between requests | at most `document_cache` (256 MiB by default) for all databases together; a document takes its stored size plus 64 bytes per node | `[storage] document_cache` |
| The in-memory request log | `keep` x about 5 KB (50 MB by default) | `[log] keep` |

The first line is the big one. Queries share one budget,
`query_memory_total`, which is **half the machine's memory** by default
(or half the container's limit). The other half covers the page caches,
uploads, the operating system and its file cache (which makes reading
the database files fast). Each query also has a limit of its own,
`query_memory`, so one query cannot take the whole budget. When the
running queries hold all of the budget, the next one that needs memory
fails with `urdr:LIMT0005` and can be sent again later; nothing waits
and nothing runs the server out of memory. The memory count is an
estimate, meant to stop a runaway query rather than to measure exactly,
so the headroom matters: the audit's test of 16 queries over a 100 MB
file at once stayed within the budget, where before this budget they
took 7.9 GB of a 15 GB machine.

What counts is what a query holds, including every XML document it
reads or parses, at the size of its tree: about four to six times the
file. So a query over a 100 MB file holds about 500 to 650 MB, and the
default 2 GiB per query allows files of about 280 MB.

A query runs long loops on several cores (up to four, `query_cores`),
and each of its threads may hold `query_memory`. All queries together
start at most `query_helper_threads` such threads, one per core by
default. What all those threads hold together still stays within
`query_memory_total`. Set `query_helper_threads` lower, or
`query_cores = 1`, where many queries run at once and the time of each
matters less than how many get done.

Several threads finish a query sooner and use more processor time for
it: on four threads up to twice the processor seconds of one for the
same work (a stylesheet that numbers 47,000 nodes: 3.4 s of processor
time on one thread, 6.6 s on four, done in three quarters of the
time). A server whose cores are all busy with queries gains nothing
from that. `query_helper_threads` is what keeps it in check: the
helper threads are counted for the whole server, and a query that
finds none free runs on the thread it has. Set it lower than one per
core, or `query_cores = 1`, where many queries run at once and the
time of each matters less than how many get done.

### For an 8-core server with 64 GB of memory

```toml
[limits]
query_memory = "2GiB"        # default
query_memory_total = "32GiB" # default: half the machine's memory
running_queries = 32         # default: 4 per core
query_time = "1m"            # default 5m
connections = 512            # default
connections_per_address = 32 # default 64
upload_buffer = "256MiB"     # default 512MiB
document_size = "512MiB"     # default

[storage]
cache = "2GiB"               # default 1GiB, per database
```

What this gives, in the worst case: 32 GiB for all queries together,
however many run and on however many threads, plus 2 GiB of page cache
for each database you open (8 GiB for four databases), which leaves
24 GB for uploads, the operating system and its file cache.

Why these values, and what each costs:

- **Queries at once: keep 32 (4 per core).** Fewer, such as 16 (2 per
  core) with 2 GiB each, bounds memory just as well, but it makes quick
  lookups wait in line behind slow searches: when Urdr was measured at
  2 per core, the slowest 5% of quick dictionary lookups took about 40%
  longer (decision `server-limits`). Lower it only if most of your
  queries are heavy and few are quick.
- **Memory per query: keep 2 GiB.** Typical queries on an edition or a
  dictionary hold a few megabytes. 2 GiB leaves room for large reports
  over a whole corpus and for reading an XML file of about 280 MB with
  `doc()`. A query that sorts or returns more stored documents than fit
  does not fail; it gets slower
  ([Searching collections](collections.md#which-lookups-stay-fast)).
  If a legitimate query fails with `urdr:LIMT0001`, raise the limit:
  the total stays at `query_memory_total` whatever you pick, so a larger
  number only lets fewer such queries run at once.
- **Memory for all queries: keep the default.** Half the machine's
  memory. If queries often fail with `urdr:LIMT0005` while the machine
  has memory to spare, raise it, but keep it well below the machine's
  memory minus the page caches. Lower it if other programs share the
  machine.
- **Time per query: 1 minute.** Five minutes is long for a public site:
  a runaway query holds its turn and its memory for that long. Pages a
  visitor waits for should answer in seconds, so one minute catches
  mistakes early. The catch: the limit applies to every user, admins
  included, and to update queries. Before a long batch job (correcting a
  whole corpus with XQuery Update, say), restart the server with a longer
  `--max-query-time`, or run the job in smaller pieces. Importing files
  and building indexes are not queries and are not affected.
- **Connections from one address: 32.** Studio in a browser uses a
  handful of connections, the shell and clients one each, so 32 is far
  above normal use while keeping one address from taking all 512. Do not
  go much lower if many of your users sit behind one university or
  office network address (NAT), since they all count as one address.
- **Upload buffer: 256 MiB.** Only users who may write can fill it, and
  each connection may hold this much at once. 32 connections from one
  address x 256 MiB is 8 GiB at most, instead of 32 GiB with the
  defaults.
- **Document cache: keep 256 MiB, or raise it for transformations.**
  The server keeps the documents its last requests read whole, so the
  next query or transformation of the same document does not read and
  decode it again (decision `document-cache`). A kept 20 MB document
  takes about 40 MB (a TEI text) to 135 MB (a dictionary with many small
  entries). If the same few large documents are transformed again and
  again, room for all of them pays off; on a small machine, lower it or
  set `0` to keep none. Permissions are still checked on every request.
- **Page cache: 2 GiB per database.** More of each database stays in
  memory, so repeated queries read the disk less. With many large
  databases, keep 1 GiB each and let the operating system's file cache
  do the rest.

### Small, medium and large machines

| Setting | Small: 2 cores, 4 GB | Medium: 4 cores, 16 GB | Large: 8 cores, 64 GB |
| --- | --- | --- | --- |
| `running_queries` | 8 (default) | 16 (default) | 32 (default) |
| `query_memory` | `512MiB` | `1GiB` | `2GiB` (default) |
| `query_memory_total` | 2 GiB (default) | 8 GiB (default) | 32 GiB (default) |
| `query_helper_threads` | 2 (default) | 4 (default) | 8 (default) |
| `query_time` | `"30s"` | `"1m"` | `"1m"` |
| `connections` | 128 | 256 | 512 (default) |
| `connections_per_address` | 16 | 32 | 32 |
| `upload_buffer` | `64MiB` | `128MiB` | `256MiB` |
| `document_size` | `64MiB` | `256MiB` | `512MiB` (default) |
| `[storage] cache` | `256MiB` | `1GiB` (default) | `2GiB` |

`running_queries` follows the number of cores by itself (4 per core), so
leave it out of `urdr.toml` unless you want a different number. Inside a
container with a CPU limit, the server counts the cores it is allowed to
use. On the small machine, keep `document_size` above your largest
document: storing one holds it whole in memory.

### Behind a reverse proxy

The server sees the address each connection comes from and uses it for
three things: the connection cap per address, the back-off after failed
logins, and the request log. Behind a reverse proxy (nginx, Caddy, a load
balancer), every connection comes from the proxy's address. Then one
person guessing passwords makes everyone wait to log in, the per-address
cap has to be turned off (`connections_per_address = 0`), and the log
shows only the proxy. Urdr does not read `X-Forwarded-For` or similar
headers. So when you can, let people connect to Urdr directly, with the
certificate described below.

### How Urdr compares with BaseX

People coming from BaseX often ask about its limits. BaseX's defaults
([Options](https://docs.basex.org/main/Options)):

| | BaseX | Urdr |
| --- | --- | --- |
| Queries at once | `PARALLEL`: 32 transactions that use databases | `running_queries`: 4 per core (32 on 8 cores) |
| Time per query | `TIMEOUT`: 30 s; not applied to admins or to running updates | `query_time`: 5 minutes, applied to everyone |
| Memory per query | none; all queries share the Java heap | `query_memory`: 2 GiB each |
| Memory in total | the Java heap: the start scripts set no `-Xmx`, so Java's default applies (a quarter of the machine's memory, 16 GB on 64 GB) unless you set `BASEX_JVM` | `query_memory_total` for queries (half the machine's memory), plus the parts above |
| Idle clients | `KEEPALIVE`: dropped after 10 minutes | open transactions rolled back after `transaction_idle_time` (5 minutes) |

The main difference: in BaseX one query that grows too big fills the
shared heap and can make every query fail with `OutOfMemoryError`, while
in Urdr that query fails on its own, and a query that finds the shared
budget used up fails with `urdr:LIMT0005` while the others carry on.

## Stopping and restarting

A server that is stopped cleanly writes everything it holds in memory
to the database files and closes them. One that is killed leaves the
next start to replay its log first: that is safe, nothing acknowledged
is lost, but after a big import it can take a minute or more (30 to 80 s
after a 1 GB import). Beside clients that save without a break, up to
768 MB of log can wait to be replayed. In a test with a 1 GB database
that took 5 to 6 seconds (decision `checkpoints-beside-jobs`). Urdr stops cleanly on Ctrl-C and on `SIGTERM`, the
signal `docker stop`, `systemctl stop` and a plain `kill` send. Queries
that run then are cancelled rather than waited for. What
matters is that the service manager waits long enough before it gives
up and kills the process:

- **Docker Compose:** `stop_grace_period: 2m` on the Urdr service, as in
  the examples on this page and the repository's `docker-compose.yml`.
  Docker's own default is 10 s.
- **systemd:** `TimeoutStopSec=2min` in the unit (the default is 90 s).

Only one server can use a data folder at a time. A second one, or
`urdr upgrade` beside a running server, stops with "already in use by
another urdr server or upgrade" and changes nothing. If you see that
message after a restart, the old server is still closing its databases:
wait until it has ended and start again.

### When a database cannot be opened

One broken database does not keep the server from starting. If its files
are damaged or its disk is full, the others work as usual, the server's
log has an `ERROR` line with the reason, and requests to that database
fail with `urdr:STOR0001`. The server leaves its files as they are.

| What happened | What the server does | What you do |
| --- | --- | --- |
| It could not be opened | Tries again when a request comes, at most every 30 seconds | Remove the cause the log names. If the files are damaged, drop the database and [restore a backup](backups.md) under its name. |
| Its disk was full while it ran | Refuses changes, still answers queries, and takes changes again by itself once there is room | [Make room](compaction.md#when-the-disk-gets-full). The log says how much is needed. No restart. |
| Its disk failed in another way while it ran | Refuses changes until a restart, still answers queries | Check the disk, then restart the server. |

Everything that was confirmed before is safe, unless the disk itself lost
it. The metric `urdr_database_writable` is 0 in all three cases, so you can be
told ([Monitoring](monitoring.md)). One case does stop the start: a
database that needs [`urdr upgrade`](upgrading.md).

## A certificate browsers trust

### What a certificate is for

The server always speaks TLS, the encryption behind `https://`. TLS has
two jobs: keeping what is sent secret, and proving to the browser that it
is talking to the real server and not to someone in between. The
certificate does the second job. It is like an ID card: anyone can print
one for themselves (a *self-signed* certificate, which is what
`urdr init --self-signed` and the compose file make), but a browser only
accepts cards issued by an authority it knows (a *certificate
authority*). A self-signed certificate encrypts just as well, but every
browser shows a warning, and people who learn to click through warnings
cannot tell when a real attacker is in between.

For a server other people use, get a certificate from an authority for
the name people type, such as `urdr.example.org`. That name must exist
in DNS and point at the server first. There are three ways to get one.

### Option 1: Let's Encrypt with certbot

[Let's Encrypt](https://letsencrypt.org) gives certificates free and
automatically. They last 90 days, and `certbot` renews them by itself.
It needs the server to be reachable from the internet on port 80 while
it proves that you control the name.

```sh
sudo apt install certbot
sudo certbot certonly --standalone -d urdr.example.org
```

The certificate and key land in `/etc/letsencrypt/live/urdr.example.org/`
as `fullchain.pem` and `privkey.pem`. Urdr reads them only when it
starts, so after each renewal copy them where Urdr can read them and
restart it. A deploy hook does that after every renewal; save it as
`/etc/letsencrypt/renewal-hooks/deploy/urdr.sh` and make it executable:

```sh
#!/bin/sh
set -e
install -d -m 0750 /etc/urdr/tls
install -m 0644 "$RENEWED_LINEAGE/fullchain.pem" /etc/urdr/tls/fullchain.pem
# The Docker image runs as uid 65532; without Docker, use the server's account.
install -m 0600 -o 65532 "$RENEWED_LINEAGE/privkey.pem" /etc/urdr/tls/privkey.pem
chown 65532 /etc/urdr/tls
docker restart urdr        # or: systemctl restart urdr
```

Run it once by hand after the first `certbot certonly`, with
`RENEWED_LINEAGE=/etc/letsencrypt/live/urdr.example.org`, and
`sudo certbot renew --dry-run` to check renewal works. A restart breaks
open connections; Studio and the clients connect again, but a running
query is lost, so certbot's renewal timer running at night is fine.

If the server is not reachable from the internet, Let's Encrypt can
still check a DNS record instead (`--preferred-challenges dns`), but that
needs a way to change your DNS from a script, which a university's DNS
rarely offers. Then use option 2.

### Option 2: from your university's IT

Most universities issue certificates for their own names. In Europe this
is usually through GÉANT's Trusted Certificate Service (in Czechia via
CESNET), and browsers trust them like any other. Ask your IT department
for a server certificate for `urdr.example.org`; they usually want a
certificate signing request, which you make like this:

```sh
openssl req -new -newkey rsa:3072 -nodes \
  -keyout privkey.pem -out urdr.csr -subj "/CN=urdr.example.org"
```

Send them `urdr.csr` and keep `privkey.pem` private. Ask for the
certificate *with the full chain* (your certificate followed by the
intermediate certificates) in PEM form; that is the file to pass as
`--cert`. These certificates last months rather than years now (200 days
at most from March 2026), so put the renewal date in a calendar.

### Option 3: a reverse proxy that handles certificates

Caddy and nginx with certbot can get and renew the certificate for you
and pass connections on to Urdr. Read [Behind a reverse
proxy](#behind-a-reverse-proxy) first: Urdr then sees every user as the
proxy. The proxy must also pass WebSocket upgrades on `/ratatoskr`, and
connect to Urdr over TLS, since Urdr speaks nothing else (trust Urdr's
self-signed `server.crt` in the proxy for that hop).

### Using the certificate

Point Urdr at the two files, with the flags `--cert` and `--key` or in
`urdr.toml`:

```toml
listen = "0.0.0.0:7878"
cert = "/etc/urdr/tls/fullchain.pem"
key = "/etc/urdr/tls/privkey.pem"
```

With Docker Compose, mount the folder into the container and name the
config file. (The image is private: log in with `docker login ghcr.io`
and an account that has access, or
[build it yourself](https://github.com/urdr-db/database/blob/main/docs/server.md#docker).)
Arguments in `command` replace the image's default command, so give all
of it:

```yaml
  urdr:
    image: ghcr.io/urdr-db/urdr:VERSION
    command: ["serve", "--data-dir", "/data", "--config", "/etc/urdr/urdr.toml",
              "--studio", "/usr/share/urdr/studio"]
    ports:
      - "7878:7878"
    volumes:
      - urdr-data:/data
      - /etc/urdr:/etc/urdr:ro
    restart: unless-stopped
```

Here `/etc/urdr/urdr.toml` holds the `listen`, `cert` and `key` lines
above and the limits from the first half of this page. Leave `--hostname`
and `--self-signed` in the `init` service as they are: they only matter
when no certificate is given. Open the port in the firewall only to the
networks that need it, and see [Running Urðr Studio](https://github.com/urdr-db/studio/blob/main/docs/running.md#opening-it-to-a-network)
for the rest of the checklist before opening the server to a network.

**An image without Studio.** Each release also has an image that holds
only the server, without Urðr Studio, tagged `VERSION-headless` (and
`headless` for the newest release that is not a pre-release): `ghcr.io/urdr-db/urdr:VERSION-headless`.
It is smaller and serves nothing under `/studio/`, which suits a server
only your own application and scripts talk to. It has no Studio folder,
so leave `--studio /usr/share/urdr/studio` out of its `command`; people
can still reach it with the desktop app or `urdr shell`.

## Keeping stored data private

Urdr encrypts everything that travels between clients and the server
(TLS, above), but it does **not** encrypt the files it keeps on disk:
databases, the write-ahead log, backups and exports are plain to anyone
who can read the disk. A stolen laptop, a discarded drive or a backup
copied off a share can be read without any Urdr password. Think of TLS
as a locked van and disk encryption as a locked warehouse: Urdr provides
the van, and you choose the warehouse (decision `data-at-rest`).

So put these on encrypted storage:

| What | Where it is by default |
| --- | --- |
| Databases, users, the write-ahead log | the data directory (`--data-dir`) |
| The TLS key and the initial admin password | `<data-dir>/tls/` and `<data-dir>/security/` |
| Backups | `[backups] folder`, `<data-dir>/backups` unless set |
| Exports | wherever you write them |

How, depending on where Urdr runs:

- **Linux server:** LUKS (`cryptsetup`) on the disk or partition that
  holds the data directory and the backups folder.
- **Windows:** BitLocker. **macOS:** FileVault.
- **Cloud machines:** turn on the provider's volume encryption for the
  disks and snapshots, and for any bucket that receives backups.
- **Docker:** the volume lives on the host, so encrypt the host's disk.

Encryption at the disk level protects a disk that is switched off or
taken away. While the server runs, the disk is open, so the file
permissions still matter: the Docker image runs as uid 65532, and
without Docker run the server under its own account and keep the data
directory readable only by it.

### Starting over with a clean server

Sometimes the safest step is to return a server to the state it had
when it was first set up: after a suspected break-in, when an
administrator leaves, or when the `admin` password is lost. Urdr has no
way to recover a lost password, because any such way would also be a back
door. Starting over keeps your documents and throws away everything
that controls who may reach them: users, roles, grants, login tokens,
folders and hosts opened at runtime, and the TLS key if you make a new
one.

1. **Export the data**, while you can still log in as a user who may
   read it: `urdr export` for each database (see
   [Backups](backups.md#exporting-as-plain-files)). An export holds no
   users or grants. If no one can log in any more, start from your last
   export instead.
2. **Stop the server** and move the old data directory aside, out of
   reach of the new server. Keep it until the new one works, then
   remove it as below.
3. **Initialise a new one**: `urdr init --data-dir NEW_DIR`, with
   `URDR_ADMIN_PASSWORD` set or not, as on the first start
   ([Getting started](getting-started.md)). Add `--self-signed` or put
   your certificate in place, as before.
4. **Start the server** with the same settings and `urdr import` each
   export. Then create the users and grants again, giving each person
   only what they need.

To avoid being locked out in the first place, keep a second
administrator, used only for emergencies, with its password stored
somewhere safe.

### Removing a server's data for good

To retire a server, stop it, then delete the data directory, the backups
folder and any exports. On encrypted storage, destroying the disk's key
(for example `cryptsetup erase`, or deleting the cloud volume) makes
every copy unreadable at once, including bytes an SSD kept after the
files were deleted. Without disk encryption, deleting files does not
reliably remove them from an SSD.

## Security fixes and reporting a flaw

A server you run is only as safe as the version on it, so it helps to
know which versions get fixes, where fixes are announced, and what to do
if you find a hole yourself. The rules are in
[`SECURITY.md`](../../SECURITY.md) (decision `security-policy`); in short:

- **Which versions get fixes.** Only the latest 0.x minor line, such as
  0.7, gets security fixes, as a patch release without new features
  (0.7.1, 0.7.2 and so on). Earlier lines and pre-releases (`-rc`,
  `-alpha`) do not: update to the latest release. 1.0 will say how long
  each line is supported.
- **Where fixes are announced.** Every fixed flaw that reached a release
  gets a [GitHub Security Advisory](https://github.com/urdr-db/database/security/advisories)
  with the affected and fixed versions, the severity (High, Medium or
  Low), and how to fix or work around it, and the release notes list it
  under a **Security** heading. To hear about them, choose **Watch** >
  **Custom** > **Security alerts** on the repository's GitHub page.
- **Reporting a flaw.** Do not open a public issue. Use **Report a
  vulnerability** on the repository's
  [Security tab](https://github.com/urdr-db/database/security), which
  only the maintainers see. You get an answer within 7 days and an
  assessment within 14; the flaw is made public when the fix is out, or
  after 90 days at most. Flaws in Urðr Studio (in the browser or the
  desktop app) and in the VS Code extension go to their own
  repositories' Security tabs,
  [urdr-db/studio](https://github.com/urdr-db/studio/security) and
  [urdr-db/vs-code-extension](https://github.com/urdr-db/vs-code-extension/security);
  if you are not sure where a flaw belongs, report it here.

How Urdr is secured, and how it measures up to the EU Cyber Resilience
Act, is set out in the [risk assessment](../security/risk-assessment.md)
and the [self-assessment](../security/cra-self-assessment.md).

### Checking what a release is built from

Urdr is built from hundreds of other libraries, and a flaw announced in
one of them may or may not affect you. Each release therefore carries a
**software bill of materials** (SBOM): a list of every component, with
its version and licence, like the ingredients label on food (decision
`release-sboms`). There are two, in CycloneDX JSON, a format that
scanners such as Dependency-Track, Trivy or Grype read:

| File | Describes |
| --- | --- |
| `urdr-VERSION.cdx.json` | the `urdr` program, for every platform |
| `urdr-client-VERSION.cdx.json` | the TypeScript client, `@urdr/client` |

They sit on the release page beside the downloads, with their lines in
`SHA256SUMS`. The Docker image is the server and Studio on a minimal
base, so the first describes its server. Up to 0.5.2 each release also
had `urdr-studio-VERSION.cdx.json` for Urðr Studio; Studio is now
released on its own, in urdr-db/studio, and its releases have no SBOM
yet. The image's base and the desktop app have none either.

Since 0.6.0, the program also carries the list inside
itself, like an ingredients label printed on the food and not only on the
box. You can check an image or an installed program at any time, also long
after its release, when new flaws have become known:

```sh
trivy image ghcr.io/urdr-db/urdr:VERSION
cargo audit bin /usr/local/bin/urdr
```

Before a release is published, the same scan has to pass for its Docker
images (decision `image-scan`).

## Urdr behind your own application

A common setup is a web application that keeps its data in Urdr, with a
proxy such as Caddy in front that gets the public certificate. Only the
application should face the internet; Urdr should be reachable from the
application and nothing else.

### How the pieces talk

Docker Compose gives the services of one file their own private
network, like an office's internal phone line: they reach each other by
service name (`urdr`, `app`), and nothing outside reaches a service
unless you publish one of its ports. So Urdr gets no `ports:`, and the
application connects to it directly, at `urdr:7878`.

Caddy is not in that path, and cannot be: the clients speak Urdr's own
protocol over TLS (the ALPN id `ratatoskr/1`), not HTTP, so an HTTP
proxy has nothing to pass on. Caddy only sits between the internet and
your application.

### The certificate on the inside

Urdr always speaks TLS, also on a private network; there is no setting
for plain connections. That costs little: the self-signed certificate
that `urdr init --self-signed` makes is enough here, because only your
application needs to trust it, and you hand it that one file.

The client checks two things about the certificate:

1. **That it trusts it.** Pass the certificate as `ca` (TypeScript) or
   `ca_pem` (Rust). Do not turn checking off instead: the login never
   sends the password, but an unchecked connection lets anyone in
   between read the queries and results.
2. **That the name on it is the name you connected to.** `init` writes
   the names given with `--hostname` (repeatable) into the certificate,
   `localhost` when none is given. The application connects to `urdr`,
   so make the certificate with `--hostname urdr`. For a data volume made
   earlier with only `localhost`, `init --exists-ok` does not make a new
   certificate; keep it and tell the client which name to expect with
   `servername: "localhost"` instead.

### The compose file

```yaml
services:
  caddy:
    image: caddy:2
    ports: ["80:80", "443:443"]
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy-data:/data
    networks: [edge]
    restart: unless-stopped

  app:
    build: ./app
    environment:
      URDR_HOST: urdr
      URDR_USER: app
      URDR_PASSWORD_FILE: /run/secrets/urdr_app_password
    secrets: [urdr_app_password]
    volumes:
      - ./certs/urdr.crt:/certs/urdr.crt:ro
    networks: [edge, backend]
    depends_on: [urdr]
    restart: unless-stopped

  # Sets up the data volume on the first start; does nothing later.
  init:
    image: ghcr.io/urdr-db/urdr:VERSION
    command: ["init", "--data-dir", "/data", "--self-signed",
              "--hostname", "urdr", "--hostname", "localhost", "--exists-ok"]
    environment:
      URDR_ADMIN_PASSWORD: ${URDR_ADMIN_PASSWORD:-}
    volumes:
      - urdr-data:/data
    networks: [backend]

  urdr:
    image: ghcr.io/urdr-db/urdr:VERSION
    depends_on:
      init:
        condition: service_completed_successfully
    # No ports: only services on `backend` can reach it.
    volumes:
      - urdr-data:/data
    networks: [backend]
    restart: unless-stopped
    stop_grace_period: 2m

networks:
  edge: {}
  # internal: no route to the internet, in or out.
  backend:
    internal: true

secrets:
  urdr_app_password:
    file: ./secrets/urdr_app_password

volumes:
  caddy-data:
  urdr-data:
```

`internal: true` also stops Urdr from reaching the internet. Leave it
out if your queries download schemas or fetch from other hosts
([Configuration](configuration.md)).

The Caddyfile sends the public site to the application only:

```text
example.org {
    reverse_proxy app:3000
}
```

After the first start, copy the certificate out once for the
application. It is the public half only; the key stays in the volume.

```sh
mkdir -p certs
docker compose cp urdr:/data/tls/server.crt certs/urdr.crt
docker compose restart app
```

### The application

Give the application its own user with only the grants it needs, never
`admin` ([Permissions](../security/permissions.md)). Then, with
`@urdr/client`:

```ts
import { readFileSync } from "node:fs";
import { connect } from "@urdr/client";

const db = await connect({
  host: process.env.URDR_HOST,          // "urdr", the service name
  port: 7878,
  username: process.env.URDR_USER,
  password: readFileSync(process.env.URDR_PASSWORD_FILE!, "utf8").trim(),
  ca: readFileSync("/certs/urdr.crt", "utf8"),
  // servername: "localhost",           // only for a certificate without `urdr`
});
```

`ca` trusts only the files you pass, not the system's list as well, which
is right here. `NODE_EXTRA_CA_CERTS` is not needed for the client; it
matters only if the application also calls Urdr's HTTP API with
`fetch`. With the Rust client, `urdr_client::ConnectOptions` takes the
same file as `ca_pem`, and the expected name as `server_name`. See [Connecting from
TypeScript](typescript/connecting.md) or [Connecting from
Rust](rust/connecting.md) for login tokens and the other settings.

### Reaching Studio and the shell

With no published port, Studio and `urdr shell` cannot reach the server
from outside either. The simplest way in is an SSH tunnel: think of it
as a private extension cord that makes a port on your computer lead to
a port on the server, carried inside your SSH login. Publish Urdr's port
on the server's loopback address only, so it is still closed to the
internet:

```yaml
  urdr:
    ports: ["127.0.0.1:7878:7878"]
```

The desktop app can do the rest itself: switch on **Connect through SSH**
in its connect form, name the SSH host (`you@server`) and connect to
`localhost:7878` ([Studio on the desktop](https://github.com/urdr-db/studio/blob/main/docs/desktop.md#through-ssh)).
For the shell or Studio in the browser, keep this running on your
computer while you work:

```sh
ssh -N -L 7878:localhost:7878 you@server
```

Now `localhost:7878` on your computer is Urdr. The certificate names
`localhost` (the second `--hostname` above), so it fits as it is:

- **The desktop app** ([Studio on the desktop](https://github.com/urdr-db/studio/blob/main/docs/desktop.md#certificates))
  connects to `localhost:7878`. The first time, it shows the
  certificate's fingerprint and asks whether to trust it; it remembers
  the answer, and warns if the certificate ever changes. Before you
  click **Trust**, compare the fingerprint with the server's:
  `openssl x509 -noout -fingerprint -sha256 -in certs/urdr.crt`.
- **Studio in the browser** is at `https://localhost:7878/studio/`. The
  browser has no such dialog: add `certs/urdr.crt` to the system's
  trusted certificates (on macOS, Keychain Access with "Always Trust";
  on Windows, "Trusted Root Certification Authorities"; Firefox keeps
  its own list, under Settings → Certificates), or accept the warning
  once.
- **The shell:** `urdr shell --ca certs/urdr.crt`.

Everyone who uses Studio this way needs an SSH login on the server. That
suits one or two administrators. When more people need Studio, there
are two other ways, each with a cost:

- **Open the port to known networks only.** Publish `7878:7878`, allow
  it in the firewall only from, for example, your university's address
  range, and give Urdr a real certificate for a name such as
  `urdr.example.org` ([A certificate browsers trust](#a-certificate-browsers-trust)).
  Nobody needs a tunnel or has to trust anything by hand, and both the
  desktop app and the browser work. The port is then visible to those
  networks, so follow the checklist in
  [Running Urðr Studio](https://github.com/urdr-db/studio/blob/main/docs/running.md#opening-it-to-a-network).
- **A second Caddy site for Studio**, which forwards to
  `https://urdr:7878` and trusts `certs/urdr.crt`, while Caddy gets the
  public certificate. Only the browser can use it: the desktop app and
  the shell speak Urdr's own protocol, which Caddy cannot forward. And
  Urdr sees every Studio user as Caddy's address; read [Behind a reverse
  proxy](#behind-a-reverse-proxy) for what that costs.
