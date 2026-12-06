# Cybersecurity risk assessment

- Product: the Urðr database server `urdr` (with the HTTP API and the
  Studio files it can serve), the TypeScript client `@urdr/client` and the
  Docker images, all built from this repository.
- Version assessed: `main` after 0.5.3, 6 Dec 2026.
- Kept up to date: at each minor release, and whenever a High or Medium
  finding is fixed. The periodic security reviews feed it.

This is the document the EU Cyber Resilience Act (Regulation (EU)
2024/2847, Article 13(2) and Annex VII) asks a manufacturer to keep. Urðr
is free software published without a commercial activity, so the Act most
likely does not bind it; we keep this assessment anyway (decision
`security-policy`). It is not legal advice.

## What a risk assessment is

A risk assessment answers four questions in order: **what is worth
protecting**, **who might attack it**, **where they could get in**, and
**what stops them**. Think of insuring a house: you list the valuables,
think about burglars, check every door and window, and note which ones
have locks. Each lock below points at the code and docs that hold it, so
a reviewer can check the claim. Where a door has no lock, the
assessment says so and says why that is acceptable, or what is planned.

## Intended use and environment

Urðr stores and queries XML documents (XQuery, XSLT, full-text search,
schema validation), mainly for digital humanities projects: editions,
dictionaries, letter collections. It is meant to run:

- on a server or virtual machine that one team administers, or in a
  container, reached by a small group of known users and by the team's
  own applications;
- on a researcher's own computer, listening only on `127.0.0.1`.

It is **not** meant to face the open internet with self-registration:
users are created by an administrator. The data it holds is usually
research data that will be published anyway, but unpublished drafts,
personal names in letters and user accounts deserve protection.

## What is worth protecting

| Asset | Why it matters |
| --- | --- |
| Stored documents and indexes | Unpublished work; personal data in historical or modern sources |
| User accounts and grants | Whoever controls an administrator controls everything |
| Login secrets: SCRAM credentials, login tokens, the TLS private key | Stealing one lets an attacker act as a user or as the server |
| The server machine | Queries can be allowed to read files, fetch from the network and run programs |
| Availability | A crashed or exhausted server stops a project's work and its public site |
| Users' browsers | Studio runs in the browser, with the user's login |
| Integrity of releases | A tampered download would run with the operator's rights |

## Who might attack

| Attacker | What they can do |
| --- | --- |
| Someone on the network with no account | Reach the server's port; guess passwords; send malformed traffic |
| A logged-in user with few grants | Run any query, upload documents, try to reach other users' data or raise their privileges |
| A user who may write documents others read | Plant scripts in stored pages, or modules and stylesheets that others run |
| A stranger's web page open in a user's browser | Try to reach a server on `localhost` or the internal network |
| Someone with access to a disk, backup or old laptop | Read stored files directly |
| Someone in the supply chain | Publish a bad version of a library or a CI action Urðr uses |

## Where they could get in, and what stops them

| Entry point | Main risks | Controls | Where to check |
| --- | --- | --- | --- |
| Ratatoskr binary protocol and WebSocket, port 7878 | Password guessing, eavesdropping, oversized messages before login | TLS always on (rustls); SCRAM-SHA-256(-PLUS) logins; back-off after 5 failures, shared with HTTP; only 64 KiB messages before login; connection limits per server and per address; WebSocket accepts only the server's own origin unless more are listed | `docs/security/authentication.md`, `docs/guide/security.md` (logins, connection limits, which web pages may connect), decision `websocket-origin` |
| HTTP API `/v1`, same port | As above, plus browser attacks on stored content | HTTP Basic only over TLS, or 1-hour tokens stored as SHA-256; CSRF guard on `Sec-Fetch-Site`; `nosniff` and `Content-Security-Policy: sandbox` on every answer; request log without query strings or credentials | decision 75, `docs/guide/security.md` (stored pages, request log) |
| Studio files under `/studio/` | Script injection in the user's browser | Strict content security policy (own scripts only, no inline or `eval`, no framing); Studio is built and released in urdr-db/studio and pinned by checksum in `studio.lock` | `docs/guide/security.md`, decision `studio-repository` |
| Queries, modules and stylesheets | Privilege escalation, reading others' data, crashing the server | Grants checked in the engine on every operation; a module or stylesheet loads only if its writers hold every privilege of the caller; memory budget, time limit and nesting limit per query; parsers fuzzed | `docs/security/permissions.md`, `docs/guide/security.md` (modules, query limits) |
| The sandbox: files, network, programs, schema sites | Reaching the host system | Closed by default; each opening needs both a server setting and a user grant; protected directories (data, security, TLS) never reachable or writable; links not followed; only public addresses fetched, redirects re-checked | `docs/guide/security.md` (sandbox) |
| User management | A user manager making themselves administrator | A manager hands out only what they hold; only administrators give the `admin` role or restore backups | decision 76, decision `database-backup` |
| Metrics port (off by default) | Information leak | Off unless set; warning when not on loopback; no query text, content or user names | decision `server-metrics` |
| Files on disk: data, write-ahead log, backups, exports | Theft of a disk or backup | **Not encrypted by Urðr.** Operators keep them on encrypted storage; the server refuses to start if other accounts can read `security/` or write the data directory | decision `data-at-rest`, `docs/guide/production.md` |
| Dependencies and CI | A compromised library or action | `cargo deny` (advisories, licences, sources), Dependabot, actions pinned to commits, SBOMs on every release, `unsafe` only in three crates | `deny.toml`, decision `release-sboms`, `cargo xtask check-layers` |
| Releases | Tampered downloads | Built only by the release workflow from a tested commit; `SHA256SUMS`; image runs distroless as a non-root user | `docs/releasing.md` |

## Risks we accept, and why

| Risk | Why it is acceptable now | What would change it |
| --- | --- | --- |
| Stored files are not encrypted by Urðr | Disk encryption covers every file the server and the system write, including bytes an SSD keeps after a delete; databases usually rely on it | A user who cannot use disk encryption (decision `data-at-rest`) |
| The server does not update itself | An unplanned restart or format change is a risk of its own for a database; operators choose when to update, and advisories tell them when it is urgent | A desktop app that runs a server for one user |
| A lost administrator password cannot be recovered | Recovery would be a back door; the procedure is to keep a second administrator, or start a clean server and import an export | An offline reset command run on the server machine, if users ask for one |
| Release checksums are not signed | Downloads come over HTTPS from GitHub and GHCR, and SBOMs list the contents | Build attestations, planned now that the repository is public |
| Open findings L4 (SCRAM `n` flag) and L5 (fixed iteration count for unknown users) | Both need an attacker who already holds a trusted certificate, or iteration counts that differ from the default | Fixed in a coming release |

## Security properties checked by tests

- Permissions: `crates/urdr-engine/tests/permissions.rs`, `backup.rs`.
- Sandbox: `crates/urdr-security/tests/sandbox.rs`.
- HTTP headers and logins: `crates/urdr-http-api/tests/api.rs`.
- Crash safety: the storage crash simulation (`urdr-sim`) and the crash
  and soak drills of the production readiness audit.
- Parsers: fuzz targets in `fuzz/`.

## Review history

| Date | Review | Result |
| --- | --- | --- |
| 19 Nov 2026 | Baseline security review | 2 High, 4 Medium, 6 Low; all High fixed |
| 23 Nov 2026 | Weekly review | H3, M5, M6 found and fixed |
| 24 Nov 2026 | Release sweep | M7 found and fixed |
| 30 Nov 2026 | Weekly review | M8 found and fixed (0.5.1) |
| 6 Dec 2026 | This assessment | Open: L4, L5 (product); M4 (CI only) |
