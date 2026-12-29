# Backups and restore

## What a backup is

A **backup** is a packed copy of one database, taken at one moment: the
same tight copy that [compaction](compaction.md) makes, but kept aside
instead of replacing the database. Think of it as photocopying a whole
notebook and filing the copy in a drawer: you can keep working in the
notebook, and if something goes wrong you can start a new notebook from
the copy.

It matters because a database file holds data that exists nowhere else
once you edit it inside Urdr. A crash does not lose committed data (the
log takes care of that), but a wrong update or a dropped database does,
and only a backup brings it back.

Decision `database-backup`; full protocol detail in
[`spec/protocol/README.md` §4c](../../spec/protocol/README.md).

## Where backups live

The server keeps backups in its backups folder, one folder per database
and one subfolder per backup (`<backups>/<database>/<id>/`). By default
that is `backups/` in the data directory. A backup stays there until
someone deletes it, also after its database is dropped.

A backup on the same disk as the databases protects against mistakes,
such as a wrong update or a dropped database, but not against losing the
disk. Put the backups folder somewhere else: a second disk, or a network
share (NAS) mounted on the server's machine.

```toml
# urdr.toml
[backups]
folder = "/mnt/nas/urdr-backups"
```

(`urdr serve --backups-folder /mnt/nas/urdr-backups` does the same.) A
folder you set must exist: the server refuses to start without it, so an
unmounted share never fills the local disk instead.
Restore and `urdr upgrade` use the same folder. To keep a copy on
another machine without a share, download it (see [Copying a backup to
another machine](#copying-a-backup-to-another-machine)).

Each backup has an **id** made from the time it was taken, in UTC, such
as `20261121T054500Z`. Ids sort in the order the backups were made. A
backup is named by its database and its id.

## What you can do

| Action | Who may do it | What happens |
| --- | --- | --- |
| Back up a database | `manage` on the database | Queries and changes go on while the copy is made, a little more slowly; the backup holds the database as it was when it began. When it answers, the backup is safely on disk. A failed backup leaves nothing behind. Cancelling does not stop a backup once it has started. |
| List backups | anyone | an administrator sees every backup; anyone else sees the backups of the databases they may manage now. You can list one database's backups only. |
| Restore a backup | the `admin` role | Creates a **new** database from the backup, as it was when the copy was taken. The name must be free (`urdr:RES0002` otherwise). |
| Delete a backup | the `admin` role | Removes the backup's files. |

**What waits for what.** A compaction and an index build at the end of an
import wait until the backups running on that database have ended.
Restoring, creating or dropping one database does not hold up the others.
Stopping the server, or dropping the database, ends a running backup with
an error, and nothing of it is left.

**Restore never overwrites.** To put a backup in place of a database,
drop the database first, then restore under its name. This is on purpose,
so that one wrong call cannot wipe current data.

**Grants are not part of a backup.** Whoever restores gets `manage` on the
restored database, as on any database they create, and nobody else gets
anything. That is also why only administrators may restore: a backup can
hold data whose access was taken away since, and a new manager of a
database with the same name must not get the old data back. Managing
users is not enough either, because it would let a user manager read any
database by restoring it (decision `database-backup`).

Errors: an unknown database or backup id is `urdr:RES0001`, a malformed
name `urdr:RES0003`.

## How to use it

Backups are available from `urdr shell`, from programs over the
protocol, and in Studio's Settings pages:

```text
urdr> \backup dict
backed up dict as 20261121T054500Z: 48211 records, 41.3 MB
urdr> \backups
dict 20261121T054500Z  2026-11-21 05:45:00Z  48211 records, 41.3 MB
urdr> \restore dict 20261121T054500Z dict-yesterday
urdr> \delete-backup dict 20261121T054500Z
```

| Where | How |
| --- | --- |
| Shell | `\backup DB`, `\backups [DB]`, `\restore DB ID NAME`, `\delete-backup DB ID` ([`docs/shell.md`](../shell.md)) |
| Rust client | `backup_database(name)`, `list_backups(database)` (`""` for every database), `restore_database(database, id, new_name)`, `delete_backup(database, id)` |
| TypeScript client | `backupDatabase(name)`, `listBackups(database?)`, `restoreDatabase(database, id, newName)`, `deleteBackup(database, id)` ([`clients/typescript/README.md`](../../clients/typescript/README.md)) |
| Protocol | `BackupDatabase`, `ListBackups`, `RestoreDatabase`, `DeleteBackup` |
| Rust (embedding Urdr) | `Session::backup_database`, `list_backups`, `restore_database`, `delete_backup`, after `Engine::with_backups(folder)`. Without a backups folder these fail with `urdr:NIMP0001`. |

## Scheduled backups

The commonest way to lose data is a backup nobody remembered to make. The
server can make them by itself (decision `backup-schedule`):

```toml
# urdr.toml
[backups]
folder = "/mnt/nas/urdr-backups"
every = "24h"     # how often
at = "03:00"      # the time of day, in the server's timezone
keep = 7          # scheduled backups kept of each database
```

That backs up every database each night at three. After each new backup,
the oldest scheduled ones beyond the newest seven are deleted, so the
folder holds a week of nights. Backups made by hand (`\backup`, Studio)
are never deleted by the schedule, nor counted. `databases = ["dict"]`
backs up only the databases named.

- Queries and changes go on while a database is copied, as with any
  backup, but somewhat more slowly. Choose a quiet time with `at`.
- Each scheduled backup is an ordinary backup: `\backups` lists it, and
  it is restored like any other.
- Each run is written to the server's diagnostic log
  (`scheduled backup of dict: 20261129T020000Z, 48211 records, 41.3 MB`),
  and a failure as an error. With [metrics](monitoring.md) on,
  `urdr_scheduled_backup_last_success_timestamp_seconds` lets your
  monitoring warn when a backup is missing.
- A server started within the minute `at` names backs up at once;
  otherwise the first backup waits for that time. Without `at`, the first
  comes `every` after the server starts.

All the settings, with their flags: [Configuration
reference](configuration.md).

## Copying a backup to another machine

A backups folder on the server's own disk is lost with that disk. If you
have no second disk or share to put it on, copy backups off the machine
over the network instead (decision `backup-transfer`): `urdr backup`
backs a database up and downloads the backup into a folder on the
machine where you run it.

```sh
URDR_PASSWORD=... urdr backup --host db.example.org --ca server.crt dict ./dict-2026-11-28
```

```text
backed up dict as 20261128T020000Z: 48211 records, 41.3 MB
downloaded backup 20261128T020000Z of dict to ./dict-2026-11-28: 7 files, 41.3 MB
```

With `--id 20261128T020000Z` it downloads a backup the server has already
made, such as a scheduled one, instead of making a new one. The folder
must be new or empty. Run it from a scheduled task on your own machine
(cron on Linux and macOS, Task Scheduler on Windows) to keep a copy there
every night.

To bring a backup back, to this server or another one, upload the folder;
the server keeps it as a backup of the database you name, which need not
exist, and you restore it as any other:

```sh
URDR_PASSWORD=... urdr upload-backup --host db.example.org --ca server.crt ./dict-2026-11-28 dict
urdr shell -c '\restore dict 20261128T020000Z dict'
```

- Only administrators (the `admin` role) may download or upload a
  backup, as only they may restore one: a backup holds a whole database,
  whatever its grants were.
- The folder holds the backup exactly as the server keeps it:
  `backup.json` and a `database` folder. Leave it as it is; an upload
  refuses a folder with anything else in it.
- An uploaded backup keeps the time it was taken, and its id comes from
  that time. It counts as a backup made by hand, so a schedule never
  deletes it.
- The files go in pieces of 1 MiB, several at once. A download that
  stops leaves what it wrote; run it again into a new folder. An upload
  that stops leaves nothing the server lists, and the server removes the
  rest at its next start.
- Like any backup, it can be restored by the build that made it or a
  newer one, not by an older one. For a copy any tool can read, also keep an
  [export](#exporting-as-plain-files).

| Where | How |
| --- | --- |
| Shell | `urdr backup DB FOLDER [--id ID]`, `urdr upload-backup FOLDER DB`; in the shell `\download-backup DB ID FOLDER`, `\upload-backup FOLDER DB` |
| Rust client | `download_backup(database, id, folder)`, `upload_backup(folder, database)`; one step at a time with `backup_files`, `read_backup_file`, `start_backup_upload`, `write_backup_upload`, `finish_backup_upload`, `cancel_backup_upload` |
| TypeScript client (Node.js) | `downloadBackup(client, database, id, folder)`, `uploadBackup(client, folder, database)`; the steps as `backupFiles`, `readBackupFile`, `startBackupUpload`, `writeBackupUpload`, `finishBackupUpload`, `cancelBackupUpload` |
| Protocol | `TransferBackup`, answered by `BackupTransfer` (protocol 1.19) |
| HTTP | no; backups are administration, which the HTTP API leaves out (decision `http-scope`) |
| Studio | Settings › Backups: the download button beside a backup writes it into a folder, or a zip where the browser cannot open folders; **Upload a backup** takes such a folder |

## Checking that backups are still good

A disk can change a stored file by itself, and a network copy can go
wrong, and nobody notices until the backup is needed. So each backup
carries a **checksum** of every file: a number worked out from all its
bytes, like a wax seal that shows if a letter was opened. The server
takes it by reading the files back right after writing them.

- **Restoring** compares the copy with the checksums first. A damaged
  backup is refused with `urdr:STOR0001`, and no database is made.
- **Uploading** a backup compares them too, so one that changed on the
  way is refused with `urdr:RES0003`.
- **At any time**, on the server's machine, also while the server runs:

```sh
urdr verify-backups --data-dir ./urdr-data
```

```text
dict 20261121T054500Z: whole
dict 20261128T020000Z: DAMAGED: its file data.urdr is not as it was written
letters 20261101T020000Z: not checked, it was made without checksums
3 backups: 1 damaged, 1 without checksums
```

It ends with exit code 1 if a backup is damaged, so a weekly scheduled
task can tell you. Add a database's name to check only its backups. It
reads every byte: count on a few seconds for each gigabyte.

Backups made by Urdr 0.5.3 or older have no checksums. They are restored
as before.

## How much space it takes

A backup is about the size of the database after compaction: in the
nightly dictionary benchmark, about 3 times the size of the XML (see
[How Urdr is measured](measurements.md#disk-size)). Making one also
needs that much free space while the copy is written, besides the 256 MiB
Urdr always leaves free ([When the disk gets full](compaction.md#when-the-disk-gets-full));
without it the backup stops with an error and leaves nothing behind. A schedule keeping
seven needs seven times that, per database.

## Exporting as plain files

A backup is in Urdr's own packed format: only Urdr can read it, and only
a build that knows its data-format version. An **export** is the same
data as plain files: every collection a folder, every XML document an
`.xml` file exactly as stored, every binary resource a file with its
bytes. Any tool can read it, it stays readable whatever later builds do
to the format, and it is written on your own machine, not the server's.
Think of a photo library: the backup is the app's library file, the
export is the folder of pictures.

Keep both. A backup restores fast, with every index already built; an
export is the copy that survives anything, and the one to keep somewhere
else. Its import builds the indexes again, which takes longer.

```sh
URDR_PASSWORD=... urdr export --ca server.crt dict ./dict-2026-11-28
```

The export reads the whole database as it was at one moment, even while
others write, and writes `urdr-export.json` last, listing what it wrote.
To bring it back, import the folder into a new database:

```sh
urdr shell -c '\create-database dict-restored'
URDR_PASSWORD=... urdr import --ca server.crt ./dict-2026-11-28 dict-restored /
```

Names are kept exactly, also those files cannot hold, which the export
writes another way and the import turns back. The declared full-text and range
indexes come along: the import declares them again once the documents are
stored (`--no-indexes` leaves them out). Not in an export: users, roles
and grants (on purpose: in loose files they would tell who may read
what). The details are in
[Exporting a database](../shell.md#exporting-a-database); decision
`xml-export`.

| Where | How |
| --- | --- |
| Shell | `urdr export DB FOLDER [COLLECTION]`, `\export DB FOLDER [COLLECTION]`; back with `urdr import FOLDER DB /` |
| Rust client | `export(database, collection, folder)` (`""` for the whole database), then `import(folder, database, "")` |
| TypeScript client (Node.js) | `exportPath(client, database, collection, folder)`, then `importPath(client, folder, database, "/")` |
| HTTP | no export route; a script can list in a transaction (`GET` on collections with `Urdr-Transaction`) and fetch each document in it |
| Studio | **Export to folder…** (Chrome, Edge, the desktop app) or **Export as zip** (other browsers) in a database's or collection's menu; back with Upload folder ([guide](studio.md#exporting-a-database-or-a-collection)) |
