# Scheduled backups, to a folder of the operator's choosing

Taken on 28 Nov 2026 by Martin, for work package PR-05, from a card after the audit of database basics ("a backup on the database's own disk does not survive that disk, and the commonest lost backup is the one nobody made").

The question was how backups get off the server's machine. Martin chose both ways, the schedule first: the server backs up by itself into a folder the operator chooses, and a download of a backup to the client follows in its own package. Chosen over a download alone (it needs a protocol change and someone, or something, to run it) and over the schedule alone (a hosted server whose disks cannot be mounted elsewhere would have no way off).

- **The folder.** `[backups] folder` in `urdr.toml` (`--backups-folder`) sets where every backup is kept: those made by hand, those of the schedule and those `urdr upgrade` makes. `<data-dir>/backups` stays the default. Pointing it at a second disk or a mounted network share is what takes the backups off the databases' disk; Urdr does not copy them anywhere itself.
- **The schedule.** `every` (at least one minute) backs up each database, or those `databases` names, one after another; `at` (`HH:MM`, in the server's `timezone`) sets the time of day of the first, and a server started within that minute backs up at once. Writes to a database wait while it is copied, as for any backup, which is why a quiet time is worth choosing. There is no schedule unless `every` is set. Chosen over a cron-like expression (more to learn and to get wrong, for a daily or hourly run that most need) and over leaving scheduling to the operating system's cron (one more thing to set up, and a cron job cannot see the server's own log or metrics).
- **What is kept.** After each scheduled backup, the oldest scheduled backups of that database beyond the newest `keep` (7 by default, 0 for all) are deleted. A scheduled backup is marked as such in its `backup.json`; backups made by hand are never deleted by the schedule, nor counted. Otherwise a nightly schedule would, a week later, delete the copy someone made before a risky change. A failed backup leaves nothing behind and deletes nothing.
- **Seeing it work.** Each run is written to the diagnostic log, a failure as an error, and counted on the metrics page: `urdr_scheduled_backups_total{database,outcome}` and `urdr_scheduled_backup_last_success_timestamp_seconds{database}`, which a monitoring rule can watch for a missing backup.

No request, field or answer of the protocol changes. Scheduled backups are listed, restored and deleted as any other (decision `database-backup`). Whether a backup was scheduled is not shown by `ListBackups` yet.

## Risks

- The schedule runs as the server, not as a user: every database is backed up, whoever may manage it. That is what an operator setting it in the server's own file expects; it gives nobody access to anything, since restoring still needs the `admin` role.
- A backups folder on a network share that is not mounted when the server starts would be an empty local folder, and the backups would fill the local disk. So a backups folder that was set must exist: the server, and `urdr upgrade`, refuse to start without it. Mount shares before the server starts (in systemd, `RequiresMountsFor=`). A share that goes away while the server runs makes the next backups fail, which the log and the metrics show.
- Keeping seven backups needs seven times a database's packed size, per database.
