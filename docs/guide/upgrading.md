# Upgrading Urdr

Every database is stored in a particular **data format**: the way its
documents, indexes and catalog are laid out on disk. Now and then a new
build of Urdr changes that layout, to make data smaller or lookups
faster. Like a word processor that cannot open a file saved in a newer
version, or must convert an old one first, Urdr needs to know which
format a database is in before it reads it.

So each database records its own **data-format version** (decision
`format-upgrade`). A build opens only databases in its own format. A
database in an older format is refused with `urdr:STOR0002`, and the
message tells you to run `urdr upgrade`; one written by a newer build is
refused too, and the message says so. Refusing is safer than guessing:
reading old data with new rules could return wrong answers or damage it.

Today's builds use **data-format version 1**, the format of every
database made so far, so no upgrade is needed yet. A database made
before the version was recorded counts as version 1 and gets the record
the next time it opens.

## How to upgrade

Stop the server, install the new build, then:

```
$ urdr upgrade --check --data-dir urdr-data
library: data format 1, current
0 of 1 databases need an upgrade to data format 1
$ urdr upgrade --data-dir urdr-data
```

`--check` only reports and changes nothing. Without it, for each old
database, `urdr upgrade`:

1. **Backs it up** into the backups folder (`<data-dir>/backups`, or
   `folder` under `[backups]` in `urdr.toml`), like any other backup (see
   [Backups and restore](backups.md)), so you can go back.
2. **Copies it into the new format**, one version step at a time, the way
   [compaction](compaction.md) copies a database, and swaps the copy in.

It prints one line per upgraded database, with the backup's ID.

- **Disk space:** room for the backup plus one more copy of the largest
  database.
- **Crashes:** a crash leaves every database whole, at the version before
  or after the step it was on. Run the command again to carry on.
- **Containers:** `urdr serve --upgrade` does the same before serving,
  for setups that start the server unattended. Without it, the server
  never upgrades on its own: a surprise long start with no chance to back
  up first is worse than a clear error.

## What to know when you move to 0.6.0

The data format stays the same, so `urdr upgrade` has nothing to do. A few
things behave differently after an update from 0.5.3 or older:

- **Free disk space.** Urdr now keeps 256 MiB of the disk free and refuses
  to store anything new while less is free. On a very small disk, lower
  `disk_reserve` ([Configuration](configuration.md)), or set it to 0 to
  keep nothing free.
- **Docker.** The image is now `ghcr.io/urdr-db/urdr`. Change the name in
  your compose file, or you stay on the old version. The repository's own
  `docker-compose.yml` still has the old name: start it with
  `URDR_IMAGE=ghcr.io/urdr-db/urdr:VERSION` set.
- **Mac.** Programs are built for Apple silicon only, no longer for Intel
  Macs.
- **Clients.** Older clients still work. Update them too, for the safer
  login ([Logging in](security.md#logging-in)) and to read the server's
  health ([Monitoring](monitoring.md)).

Everything that is new is in the
[release notes](../releases/0.6.0.md).

## Index layouts

Separately, some index layouts carry their own version. When one of them
changes, the index is rebuilt by itself the first time the database
opens, with no command needed (see [Indexes](indexes.md)).
