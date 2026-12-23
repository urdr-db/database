# Database backup and restore

Taken on 20 Nov 2026, for work package P1-27.

**Form and place.** A backup is a packed copy of one database's newest
committed data, taken at one moment: the same copy compaction makes
(decision 77), written into the server's own `backups/` folder in the data
directory instead of being swapped in. Writes to the database waited while
the copy was made; since decision `copy-in-pieces` they go on. A backup survives a drop of its database
and stays until it is deleted. Chosen over streaming the copy to the
client (more protocol work and large transfers, for a first version) and
over exporting every document as XML (portable and readable, but a
restore re-imports everything and rebuilds every index). Copying a backup
off the machine is left to the administrator for now; a download can be
built on top of this later.

**Restore** creates a new database from a backup, under a name that must
be free. It never replaces a database: to put a backup in place of one,
drop the database first. Chosen over a restore that replaces a live
database when asked to, where one wrong call wipes current data.

**Who.** Anyone with `manage` on a database may back it up, as they may
compact it, and list its backups. Restoring and deleting backups needs
the `admin` role, because a backup can hold data whose grants were removed
since: after a drop, a new manager of a database by the same name must not
get the old one's data back. Grants are not part of a backup; whoever
restores gets `manage` on the new database, as on any database they
create (decision 49). Chosen over leaving everything to administrators
(owners would have to ask for every backup) and over letting managers
restore too (the leak above).

**Changed on 23 Nov 2026** (security review finding M5): restoring,
deleting and listing every backup first needed `MANAGE_USERS`. Since the
restorer gets `manage` on the copy, a user manager without any grant on a
database could read it by restoring its backup, which goes around
decision 76 (a manager hands out only what they hold). Chosen, with the
maintainer, over letting user managers restore databases they may read
(more rules, and a dropped database's readers cannot be checked) and over
documenting that `MANAGE_USERS` reaches all data.
