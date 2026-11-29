# Stored data is protected by disk encryption

Taken on 29 Nov 2026 by Martin, from the Cyber Resilience Act check
(Annex I part I, item 2e: confidentiality of stored data).

Urdr does not encrypt the files it keeps: databases, the write-ahead log,
backups and exports. Operators keep them on encrypted storage (LUKS,
BitLocker, FileVault, encrypted cloud volumes), and the production guide
(`docs/guide/production.md`, "Keeping stored data private") says so, with
the list of what to put there and how to remove a server's data for good.

Why: disk encryption protects every file the server and the operating
system write, including temporary files and bytes an SSD keeps after a
delete, and is the usual answer for databases (PostgreSQL does the same).
Built-in encryption would change the on-disk format, need key management
(a lost key loses every database) and cost speed, while protecting only
what the server itself writes.

Other options considered: page-level encryption in `urdr-io` and
`urdr-bufmgr` with encrypted WAL and backups; and documenting now with
built-in encryption planned after 1.0. Either can still follow, as a new
decision, if a user needs encryption that does not depend on the disk.
