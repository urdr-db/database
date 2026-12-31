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

| Data format | Written by | What changed |
| --- | --- | --- |
| 1 | Urdr 0.6.0 and older | |
| 2 | Urdr 0.7.0 and newer | Each document has a version number of its own beside its ID, so that a small edit can leave the rest of a large document where it is |

A database made before the version was recorded counts as version 1.

## How to upgrade

Stop the server, install the new build, then:

```
$ urdr upgrade --check --data-dir urdr-data
library: data format 1, needs an upgrade to 2
1 of 1 databases need an upgrade to data format 2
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

**Backups made before the upgrade** still work: restoring one converts the
restored copy the same way and leaves the backup as it is. That takes free
disk space for a second copy while it runs. An older build cannot restore
a backup made after the upgrade.

## What to know when you move to 0.7.1

- **From 0.7.0** there is nothing to convert: the data format stays the
  same, and clients of 0.7.0 work unchanged. Install the new build and
  restart the server.
- **It closes a security gap of 0.7.0.** Someone with `manage` on one
  database could ask for so many index checks at once that the server ran
  out of memory. Now
  [one check runs at a time](indexes.md#checking-the-indexes) and the
  others wait.
- **From 0.6.0 or older**, everything in the next section applies too.

Everything that is new is in the
[release notes](../releases/0.7.1.md).

## What to know when you move to 0.7.0

- **The data format is new.** Run `urdr upgrade` once, as above. Until
  then the server does not start. With the compose file from the
  repository: `docker compose pull`, `docker compose stop`,
  `docker compose run --rm --no-deps urdr upgrade --data-dir /data`, then
  `docker compose up -d`.
- **The first start takes longer** with large full-text indexes, because
  they are built again.
- **Some queries take longer, and are right now.** A query that looked at
  the whole document from inside an entry an index had found
  (`//e[@id = "5"]/count(//k)`) could give a wrong answer, because it saw
  only that entry. It now reads the whole document.
- **Some updates are refused.** An update query that would leave a stored
  document without exactly one root element fails with `urdr:DOC0001`. Use
  `urdr:delete-document` to remove a document
  ([Changing documents](updates.md#update-queries)).
- **Modules loaded with `fn:load-xquery-module`.** A relative location now
  means a file next to the module that makes the call, as in
  `import module`. It used to be looked up next to the query's context
  document ([Library modules](modules.md)).
- **Docker.** If you copied the repository's `docker-compose.yml`, look at
  the image's address in your copy. Until 0.7.0 the file still named the
  old one, where nothing after 0.5.2 arrives. It must be
  `ghcr.io/urdr-db/urdr`.
- **Going back.** 0.6.0 cannot open an upgraded database. Restore the
  backup that `urdr upgrade` made, with 0.6.0.

Everything that is new is in the
[release notes](../releases/0.7.0.md).

## What to know when you move to 0.6.0

The data format stays the same in 0.6.0. A few things behave differently
after an update from 0.5.3 or older:

- **Free disk space.** Urdr now keeps 256 MiB of the disk free and refuses
  to store anything new while less is free. On a very small disk, lower
  `disk_reserve` ([Configuration](configuration.md)), or set it to 0 to
  keep nothing free.
- **Docker.** The image is now `ghcr.io/urdr-db/urdr`. Change the name in
  your compose file, or you stay on the old version.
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
