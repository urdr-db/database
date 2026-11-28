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

The server keeps backups in its data directory, in `backups/`, one
folder per database and one subfolder per backup
(`<data-dir>/backups/<database>/<id>/`). There is no setting for the
place. A backup stays there until someone deletes it, also after its
database is dropped.

Copying backups to another machine or disk is up to you for now: copy
the backup's folder with your usual tools. Urdr cannot send a backup to a
client yet.

Each backup has an **id** made from the time it was taken, in UTC, such
as `20261121T054500Z`. Ids sort in the order the backups were made. A
backup is named by its database and its id.

## What you can do

| Action | Who may do it | What happens |
| --- | --- | --- |
| Back up a database | `manage` on the database | Writes to that database wait while the copy is made; queries go on. When it answers, the backup is safely on disk. A failed backup leaves nothing behind. Cancelling does not stop a backup once it has started. |
| List backups | anyone | an administrator sees every backup; anyone else sees the backups of the databases they may manage now. You can list one database's backups only. |
| Restore a backup | the `admin` role | Creates a **new** database from the backup, as it was when the copy was taken. The name must be free (`urdr:RES0002` otherwise). |
| Delete a backup | the `admin` role | Removes the backup's files. |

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

## How much space it takes

A backup is about the size of the database after compaction: in the
nightly dictionary benchmark, about 3 times the size of the XML (see
[How Urdr is measured](measurements.md#disk-size)). Making one also
needs that much free space while the copy is written.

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
| Studio | not yet |
