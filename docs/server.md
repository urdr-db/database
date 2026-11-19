# Running the server

`urdr` is the server binary (crate `urdr-server`, work package P1-22). It speaks the Ratatoskr protocol (`spec/protocol`) over TCP with TLS 1.3, ALPN id `ratatoskr/1`, default port 7878.

> Pre-alpha: this build keeps data in memory only, so it is lost when the server stops. Queries run on the evaluator as far as it goes; unsupported constructs answer `urdr:NIMP0001`.

## First start

```sh
# Pick the admin password, or leave the variable unset to have one generated.
export URDR_ADMIN_PASSWORD='a long passphrase'
urdr init --data-dir ./urdr-data --self-signed --hostname localhost
urdr serve --data-dir ./urdr-data --listen 127.0.0.1:7878
```

`urdr init` creates the built-in `admin` user (see `docs/security/authentication.md`, decision 29). Without `URDR_ADMIN_PASSWORD` it writes a random password to `urdr-data/security/initial-admin-password`, readable only by its owner.

### Certificates

TLS needs a certificate. For production, pass a certificate chain and key in PEM form:

```sh
urdr serve --data-dir ./urdr-data --cert /etc/urdr/fullchain.pem --key /etc/urdr/privkey.pem
```

For tests and local use, `urdr init --self-signed` writes `urdr-data/tls/server.crt` and `server.key`, which `urdr serve` uses by default. A self-signed certificate encrypts just as well, but clients do not trust it automatically: give them the `server.crt` file as their trusted CA (for the TypeScript client, the `ca` option).

## Data directory

| Path | Contents |
| --- | --- |
| `security/admin.scram` | The administrator's SCRAM credential (never the password) |
| `security/login-secret` | Keeps the fake login salts of unknown users stable |
| `security/initial-admin-password` | Only if the password was generated |
| `tls/server.crt`, `tls/server.key` | Only with `--self-signed` |

## Limits

| Limit | Default |
| --- | --- |
| Largest frame payload accepted | 16 MiB |
| Largest stored document | 512 MiB |
| Time from connect to login | 30 s |

Results and retrieved documents are sent in frames of at most 256 KiB, or the client's own limit if smaller. Each connection queues at most 32 outgoing frames; a client that stops reading slows its own requests instead of filling the server's memory.
