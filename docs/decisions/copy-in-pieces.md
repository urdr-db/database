# A backup copies the database a piece at a time

Taken on 23 Dec 2026 by Martin, on a decision card. It changes how
decision `database-backup` makes the copy; what a backup is and who may
make one stay the same.

**The problem.** A backup was one job on the database's thread, which
does one job at a time. Every other request, reads too, waited until the
whole copy was written: 56 seconds for 1 GB of XML.

**The choice.** Think of a librarian who closes the desk to photocopy the
archive. The database already keeps the old versions of changed records
for readers (`docs/storage/mvcc.md`), so the copy can show the archive as
it was at nine o'clock, a few pages at a time, while the desk stays open:

- The database's thread only reads the records, a few milliseconds in one
  job, from one snapshot. Other callers' jobs run between two reads.
- The thread that asked for the backup writes the records into the copy,
  while the next ones are read.
- The leaves the reader comes to next are read from the disk several at
  once. That made up for the switching between jobs, and more.
- The small trees without versions (names, paths, counters, marks) are
  read whole in the first job.

**What changes for users.**

- Reads and writes go on during a backup, more slowly, because it takes
  its share of the database's thread.
- A backup no longer needs open transactions to end. What they had not
  committed when it began is not in it.
- Two backups of a database may run at the same time.
- A build of deferred indexes and a compaction wait until the backups
  running on that database have ended.
- Dropping a database that is being backed up ends the backup with an
  error; nothing of it is left.
- Old versions of what changes during a backup are kept until it has read
  everything, so the data file may grow a little more meanwhile.

**Beside heavy saving** two more things matter. They were found, and
added, right after the first version:

- Reading for a fixed 2 ms per job is too little when other jobs take
  200 ms each: the backup would hardly move on. So each read takes a
  quarter of the time other jobs took since the last one (2 to 250 ms),
  and the backup always gets about a fifth of the thread's time.
- The old versions kept for the backup are thrown away in small pieces
  after it, not all at once at the next checkpoint. That had kept every
  request waiting for 111 seconds after a backup beside three clients that
  saved 170 KB documents without a pause.

Measured on the 1 GB dictionary (5,827 documents, 29 million records,
4 cores), with lookups, reads of documents and small saves going on:

| | Before | After |
| --- | --- | --- |
| Longest wait of a lookup | 56.4 s | 17 ms |
| Longest wait of a document | 56.4 s | 35 ms |
| Longest wait of a save | 56.3 s | 17 ms |
| Usual time of a lookup | does not run | 5.7 ms (2.4 ms without a backup) |
| The backup | 56 s | 33 s; 24 s with nothing else going on |

**Chosen over** copying the data file and the log as they are and
replaying the log on a restore. That takes less of the database's thread,
but backups would be about a third larger, a restore would have to
replay the log, and it changes how the log is trimmed, where a mistake
can lose data. This way the log, the format on disk and the backup's
files stay as they were.
