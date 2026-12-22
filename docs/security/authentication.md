# Authentication

Urdr logs users in with SCRAM-SHA-256 (RFC 5802, RFC 7677), implemented in `urdr-security` (module `scram`). Work package P1-21.

## How SCRAM works, in short

SCRAM is a challenge and response. The client never sends the password, and the server never stores it. The server keeps a *credential*: a random salt, an iteration count and two keys derived from the password with PBKDF2. During login each side proves it knows the secret, so the client also finds out if it is talking to an impostor server.

The exchange is three messages: client-first (user name and a random nonce), server-first (the nonce extended by the server, the salt and the iteration count), and client-final (the proof), which the server answers with its own signature. In the Ratatoskr protocol these travel in `AuthStart`, `AuthChallenge`, `AuthResponse` and `Ready` (see `spec/protocol/README.md` §3).

`SCRAM-SHA-256-PLUS` adds channel binding with `tls-exporter` (RFC 9266): both sides mix a value taken from the TLS session into the proof. A man in the middle who terminates TLS itself sees a different value, so the login fails. Plain `SCRAM-SHA-256` is for WebSocket clients that cannot read TLS keying material. A client that says it could bind (`y` flag) while the server offered `-PLUS` is treated as a downgrade attack and refused: somebody in between must have taken `-PLUS` off the list. The Rust and TypeScript clients say so whenever they can bind and are not offered it.

An unknown user and a wrong password give the same error, and an unknown user gets a fake but stable salt, so the answers do not reveal which user names exist. The fake credential's iteration count and salt length are copied from one of the users who exist, picked by the name, so users whose credentials were made with other numbers do not stand out either.

Passwords are used as their UTF-8 bytes; SASLprep normalization (RFC 4013) is not applied yet.

## HTTP API

The HTTP API (`/v1` on the server's TLS port, decision 75) cannot run a SCRAM exchange over plain HTTP requests, so it takes the password itself, with HTTP Basic authentication (`Authorization: Basic …`). TLS protects it on the way; the server checks it with `scram::verify_password` against the same stored credential a SCRAM login uses, and keeps nothing of it. An unknown user is checked against the same fake credential as at a SCRAM login, so the answer and its timing do not reveal whether the user exists.

Checking a password costs the full PBKDF2 work (4096 iterations or more) on every request. A client that makes many requests can trade its password for a token instead: `POST /v1/tokens` with Basic authentication returns a random 256-bit token, valid for one hour, which it then sends as `Authorization: Bearer …`. Tokens live only in the server's memory, stored as their SHA-256 with the user's `StoredKey` at the time; a restart, `DELETE /v1/tokens/current`, a new password for the user or dropping the user ends them. A user holds at most 20.

The same tokens log in over Ratatoskr with the `TOKEN` mechanism (protocol 1.9, decision `login-tokens`). A client that logged in with SCRAM asks for one with `CreateToken`, so the password never leaves it, and ends one with `RevokeToken`. A connection may ask for a fresh token whichever way it logged in, which lets Studio renew its token while it is open, but only while the user's `StoredKey` is still the one the connection logged in with: after a password change `CreateToken` is refused with `urdr:AUTH0003`, so the change ends every token for good. The `TOKEN` login has no server signature; the client relies on TLS to know the server. Studio keeps its token in the tab's `sessionStorage` and revokes it when the user logs out.

Because every Basic login costs that work, at most 4 password checks run at once (`429` beyond, after 2 seconds of waiting), and after 5 failures from one address that address waits before its next try: 1 second, doubling up to 60 seconds, until a success or 15 quiet minutes. The SCRAM login of the wire protocol counts the same failures and makes the address wait the same way, refusing its `AuthStart` with `urdr:AUTH0004` (security report M3), so an address cannot go on guessing on the other one. An IPv6 address counts by its `/64` network, which one host usually holds whole. The fifth failure from an address writes a warning to the server's diagnostic log; `TOKEN` logins and bearer tokens are not counted, since they cannot be guessed.

A browser keeps a Basic login and sends it on other sites' requests too, so the API refuses requests marked `Sec-Fetch-Site: cross-site` and takes queries only as `application/json`, which no other site can send without a CORS preflight the server never grants (`docs/http-api.md`, "Logging in").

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
