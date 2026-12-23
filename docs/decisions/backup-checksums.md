# Checksums of backups

Taken on 22 Dec 2026, after the security and reliability check of that
day (audit item S2), from Martin's choice to build all of its suggested
fixes.

A backup's `backup.json` holds the SHA-256 of every file in its
`database` folder. They are taken by reading the files back after they
are written and before the backup gets its id, so they also show a disk
that did not keep what it was given. The database does not wait for
that, as it does not wait for the copying (decision `copy-in-pieces`).

- **A restore** compares the new copy, before it is opened or gets its
  name, and refuses a damaged backup.
- **An upload** compares them when it is finished.
- **`urdr verify-backups`** compares every backup in the backups folder,
  on the server's machine, and fails if one is damaged. It needs no
  running server and does not disturb one.

The set of files must be the same too: a file that is missing or was
added counts as damage, because a stray log file could change what
opening the copy recovers.

Chosen over checking only each page's own checksum, which the files
already have: those are compared when a page is read, which for a backup
is after the restore, and they do not cover the log or a missing file.
SHA-256 over a faster checksum such as CRC-32C, because it is already
used here, misses nothing in practice, and anyone can compare it with
`sha256sum`. The price is time: a processor without SHA instructions
computes about 280 MB a second (measured with OpenSSL on the build
machine), so a backup and a restore of 3 GB each take about 11 seconds
longer there. Queries and writes do not wait for it.

Backups made before have no checksums. They are restored without the
check, and `urdr verify-backups` lists them as not checked. Older builds
restore the new backups as well, since they ignore the new entry.

Not yet: checking over the network, from the shell, a client or Studio.
That needs a new request in the protocol.
