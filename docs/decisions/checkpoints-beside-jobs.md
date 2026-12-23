# Checkpoints are written while requests run

Taken on 23 Dec 2026. Third part of "Backups and clean-up without pauses"
(decisions `copy-in-pieces` and `online-compaction`).

**The problem.** The database keeps changed pages in memory and writes a
log of the changes first, which is what a restart after a crash replays. A
checkpoint writes the changed pages into the data file, so that the log can
start afresh. One is taken after every 256 MB of log. It was one step
between two jobs of the database's thread, and every request waited for it.
Beside three clients that save documents of 171 KB into a 1 GB database
without a break, that was 600 MB of pages every two seconds: each time
nobody was served for 0.8 seconds, more than a third of the time in all.

**The choice.** Think of a shop that restocks its shelves. It used to close
the door for that. Now it does it while customers are served.

- The checkpoint is a task of its own on the database's thread. It goes on
  whenever a request waits for the disk, and for a moment after each one.
  Nearly all of its time is waiting for the disk, so it takes little from
  the others.
- It hands the disk up to 256 pages at once, and four such batches at a
  time, so that the disk has work while the thread computes.
- If so much is logged meanwhile that the next checkpoint is almost due,
  the running one gets a turn after each request, a quarter of the time the
  others took. If twice as much is logged as makes one due, the others wait
  until it has ended, so that the log stays bounded.
- Only one runs at a time. A second one waits for the first.
- A compaction puts its copy in place when no checkpoint runs, because that
  closes the files a checkpoint writes to.

**Why it is safe.** A checkpoint first notes where the log is, then writes
the pages, then records that place as the one a restart begins at. A page
that changes in between logs its whole image first, as after any
checkpoint's start, so a restart can rebuild it whatever the crash left on
the disk. That rule was there before, but nothing changed pages during a
checkpoint in the server. The crash tests now do, and found that a page
could be left out when someone had latched it during its write and not
changed it. `BufferManager::flush_changed_before` looks at such pages again.

**What changes for users.**

- No pause. Saving many large documents into a big database gets faster.
- A restart after a crash can take longer: up to 768 MB of log are read
  instead of 256 MB. Killed beside those three clients, the 1 GB database
  was back after 5 and 6 seconds instead of 2 and 4.
- Up to about 32 MB more memory while a checkpoint is written.

**Measured** on the 1 GB dictionary, 4 cores, three clients saving 171 KB
documents without a break, two runs of 25 seconds each:

| | Before | After |
| --- | --- | --- |
| Saves per second | 5.2 and 5.3 | 6.9 and 6.9 |
| Longest wait of a small request | 1.2 s | 0.6 s |

The 0.6 s are the saves that were queued before it. Importing 100 MB into
an empty collection takes as long as before.

**Compactions beside such clients.** Because saving got faster, a compaction
could no longer follow. When 128,000 changes or more are still missing in
its copy after several tries, the database's thread now slows changes down
until the compaction has ended: it pauses after each one, for as long as
the change took and up to four times as long, half a second at most, and
reads the changes for the copy in longer pieces. On 100 MB,
the compaction then takes 84 s beside one such client and 155 s beside
three, and no request waits for more than 4.1 s. Reads are not slowed down
by themselves, but wait for a pause that has begun.

**Not chosen.**

- *Writing a few pages after each request.* Simpler, and no pause is longer
  than a quarter of a second, but the thread still waits for the disk, so
  saving gets no faster.
- *A thread of its own that writes the pages.* The buffer manager lives on
  the database's thread. Sharing it would need locks on every page access.
