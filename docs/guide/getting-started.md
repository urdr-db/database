# Getting started

This page takes you from nothing to a running server you can log in to.
When it works, carry on with [Your first database](first-database.md),
which stores a few documents and queries them.

## Install

There is no released version yet, so you build Urdr from its source code.
That needs two things:

- **Rust**, the language Urdr is written in. Install it with
  [rustup](https://rustup.rs); any stable version from 1.95 on works.
  Inside the source folder, rustup fetches the release that CI uses
  (`rust-toolchain.toml`) the first time you build.
- **A C compiler**, for one cryptography library and the memory
  allocator the `urdr` program uses. Linux usually has one
  (`gcc` or `clang`); on macOS run `xcode-select --install`; on Windows
  rustup offers to install the Visual Studio Build Tools.

Then fetch the code and build the `urdr` program:

```sh
git clone https://github.com/urdr-db/database.git
cd database
cargo install --locked --path crates/urdr-server
```

The first build takes a few minutes. `cargo install` puts `urdr` in
`~/.cargo/bin`, which rustup has already added to your `PATH`, so
`urdr --version` should now answer. (If you would rather not install it,
`cargo build --release -p urdr-server` leaves the program at
`target/release/urdr`.)

Once releases start, they will also come as ready-made archives and as a
Docker image; see [`docs/server.md`](../server.md#docker). The archives
are for Linux (x86_64), Windows (x64) and Macs with Apple silicon; there
is none for Macs with an Intel processor, which can run the Docker image
or build `urdr` as above (decision `macos-apple-silicon-only`).

## The `urdr` program

Urdr is one program, `urdr`, with these commands:

| Command | What it does |
| --- | --- |
| `urdr init` | Creates a data directory and the built-in `admin` user. |
| `urdr serve` | Runs the server. |
| `urdr shell` | Connects to a server and runs queries and commands interactively. |
| `urdr import` | Loads an XML file or a folder tree into a running server. |
| `urdr export` | Writes a database or a collection of a running server into a folder as plain files (see [Exporting as plain files](backups.md#exporting-as-plain-files)). |
| `urdr compact` | Shrinks a database's files on a running server (see [Compaction](compaction.md)). |
| `urdr check` | Checks that the indexes of a database on a running server match its documents (see [Indexes](indexes.md#checking-the-indexes)). |
| `urdr backup`, `urdr upload-backup` | Copy a backup from a running server to this machine, and back (see [Backups](backups.md#copying-a-backup-to-another-machine)). |
| `urdr verify-backups` | Checks, on the server's machine, that the backups are undamaged (see [Backups](backups.md#checking-that-backups-are-still-good)). |
| `urdr upgrade` | Brings databases to a new data format (see [Upgrading Urdr](upgrading.md)). |

`urdr help COMMAND` lists each command's options.

## First start

```sh
# Pick the admin password, or leave it unset to have one generated.
export URDR_ADMIN_PASSWORD='a long passphrase'
urdr init --data-dir ./urdr-data --self-signed --hostname localhost
urdr serve --data-dir ./urdr-data --listen 127.0.0.1:7878
```

`init` answers with three lines, ending `wrote a self-signed certificate
to ./urdr-data/tls/server.crt`. `serve` says
`urdr 0.0.0 listening on 127.0.0.1:7878` and keeps running; stop it with
Ctrl-C (or the `SIGTERM` that `kill`, `docker stop` and `systemctl stop`
send), which closes the databases cleanly. Leave it running and open a second terminal for the next steps.

`--self-signed` makes a TLS certificate for testing. TLS is the encryption
web browsers use for `https`; Urdr always requires it. A self-signed
certificate encrypts just as well as a bought one, but clients do not trust
it automatically, so you hand them the file `urdr-data/tls/server.crt`:

```sh
export URDR_PASSWORD='a long passphrase'   # or leave unset to be asked
urdr shell --ca urdr-data/tls/server.crt
```

You get an `urdr>` prompt. Type `1 + 1;` and press Enter: the answer is
`2`. `\help` lists the commands and `\q` leaves.

Without `URDR_ADMIN_PASSWORD`, `init` writes a random password to
`urdr-data/security/initial-admin-password`, readable only by you.

For Docker, production certificates and the layout of the data directory,
see [`docs/server.md`](../server.md).

## Ways to talk to the server

One port (7878 by default) serves all of these:

- **The shell**, `urdr shell`, for typing queries and managing databases
  and users. Reference: [`docs/shell.md`](../shell.md).
- **HTTP API** under `/v1`, for scripts, `curl` and any language with an
  HTTP library. See [`docs/http-api.md`](../http-api.md).
- **Ratatoskr**, Urdr's binary protocol, used by the shell, the Rust
  client (`urdr-client`) and the TypeScript client (`clients/`). Spec:
  [`spec/protocol`](../../spec/protocol).
- **WebSocket** at `/ratatoskr`, the same protocol for browsers.

Not every feature is reachable from every one of these yet; see
[What works today](what-works.md).

## Loading data

```sh
URDR_PASSWORD=... urdr import --ca urdr-data/tls/server.crt ./letters library letters
```

This stores every `.xml` file under `./letters` in database `library`,
collection `letters`; sub-folders become sub-collections. The database must
exist first (`\create-database library` in the shell); the collection is
created when missing. Importing the same folder
again replaces changed documents. Details:
[`docs/shell.md`](../shell.md#importing-files). For a worked example, see
[Your first database](first-database.md).
