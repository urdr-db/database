# Login tokens

Taken on 23 Nov 2026, by Martin.

Reloading Studio's page logged the user out: Studio logs in with SCRAM and
never keeps the password, so after a reload it had nothing to log in with.
To stay logged in, a client needs something that logs it in again. The
server now hands out **login tokens** over Ratatoskr (protocol 1.9) and
accepts them with the `TOKEN` login the spec already named.

- **Server tokens, not a secret kept in the browser.** The others were
  keeping the SCRAM key derived from the password in the tab (logs in until
  the password changes, and cannot be revoked) and keeping the password
  itself (an XSS bug would leak a password that may be used elsewhere). A
  token expires after an hour, can be revoked, and reveals nothing about
  the password.
- **A new `CreateToken` request after a SCRAM login**, not the HTTP API's
  `POST /v1/tokens`: that one takes the password with HTTP Basic, so the
  password would leave the browser, and it needs the HTTP API at the same
  address. `RevokeToken` ends a token.
- **One token store.** The tokens are the HTTP API's own (in memory, kept
  as SHA-256 hashes, bound to the user's `StoredKey`, one hour, at most 20
  per user), shared with Ratatoskr, so a token works for both.
- **Renewal.** `CreateToken` is allowed on a connection that logged in
  with a token, so a client can swap its token for a fresh one before it
  runs out. It is refused (`urdr:AUTH0003`) once the user's credential
  changed since the connection logged in, so a password change still ends
  every token for good. A stolen token can be renewed too, but whoever
  holds a token can already keep a connection open, so renewal adds no new
  power.
- **Studio** keeps its token in `sessionStorage`: it survives a reload of
  the tab and is gone when the tab closes, and each new tab logs in once.
  The others were `localStorage` (a shared computer stays logged in) and an
  `httpOnly` cookie (cookies and their cross-site risks on the server, and
  no use to the offline Studio, which talks to other origins). Studio
  renews its token every 30 minutes while it is open and revokes it on Log
  out.
- **Every tool** (decision `tool-parity`): the Rust client's
  `create_token`, `revoke_token` and `ConnectOptions::token`; `urdr
  shell`'s `\token` and `\revoke-token`, and the `URDR_TOKEN` environment
  variable (not an option, which the process list would show); the
  TypeScript client's `createToken`, `revokeToken` and `token` login.
