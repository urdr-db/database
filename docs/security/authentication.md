# Authentication

Urdr logs users in with SCRAM-SHA-256 (RFC 5802, RFC 7677), implemented in `urdr-security` (module `scram`). Work package P1-21.

## How SCRAM works, in short

SCRAM is a challenge and response. The client never sends the password, and the server never stores it. The server keeps a *credential*: a random salt, an iteration count and two keys derived from the password with PBKDF2. During login each side proves it knows the secret, so the client also finds out if it is talking to an impostor server.

The exchange is three messages: client-first (user name and a random nonce), server-first (the nonce extended by the server, the salt and the iteration count), and client-final (the proof), which the server answers with its own signature. In the Ratatoskr protocol these travel in `AuthStart`, `AuthChallenge`, `AuthResponse` and `Ready` (see `spec/protocol/README.md` §3).

`SCRAM-SHA-256-PLUS` adds channel binding with `tls-exporter` (RFC 9266): both sides mix a value taken from the TLS session into the proof. A man in the middle who terminates TLS itself sees a different value, so the login fails. Plain `SCRAM-SHA-256` is for WebSocket clients that cannot read TLS keying material. A client that says it could bind (`y` flag) while the server offered `-PLUS` is treated as a downgrade attack and refused.

An unknown user and a wrong password give the same error, and an unknown user gets a fake but stable salt, so the answers do not reveal which user names exist.

Passwords are used as their UTF-8 bytes; SASLprep normalization (RFC 4013) is not applied yet.

## Stored credentials

A credential is stored as text in the same layout PostgreSQL uses:

```text
SCRAM-SHA-256$<iterations>:<salt>$<StoredKey>:<ServerKey>
```

All three binary fields are base64. New credentials use 4096 iterations and a 16-byte salt.

## The first administrator

A new database has one built-in user, `admin` (decision 29). When the server initializes a data directory:

- if the environment variable `URDR_ADMIN_PASSWORD` is set (at least 8 characters), that is the administrator's password;
- otherwise the server generates a random password (144 bits), writes it once to an owner-only file in the data directory and tells the operator where it is.

Only the SCRAM credential is kept after that. The administrator's password cannot be changed through the server; other users, their roles and what they may do are described in `docs/security/permissions.md`.
