//! Sharing a database's thread between its callers' jobs and work that
//! takes long: copies ([`crate::copies`]) and collecting old versions.
//!
//! The thread runs its jobs in turn, so long work is cut into pieces, with
//! other jobs in between. Pieces of a fixed length do not do: beside an
//! import, each piece of 2 ms would wait for several stores of 200 ms, and
//! the work would hardly move on. So a piece takes a quarter of the time
//! that other jobs took since the last one. Beside small requests that is a
//! few milliseconds, which nobody notices. Beside big ones it is more, but
//! still short against what these wait for each other, and the work always
//! gets about a fifth of the thread's time.

use std::cell::Cell;
use std::time::{Duration, Instant};

use urdr_txn::Database;

use crate::error::EngineError;
use crate::resources::txn_error;

/// How long a piece takes at least. Long enough that little is spent on
/// switching threads, short enough that a request that waits for one hardly
/// notices.
const LEAST: Duration = Duration::from_millis(2);

/// How long a piece takes at most.
const MOST: Duration = Duration::from_millis(250);

/// Long work gets one part of the time for so many parts of other jobs.
const OTHERS_PARTS: u32 = 4;

/// How long the pieces of one kind of work may take.
#[derive(Default)]
pub(crate) struct Turns {
    /// Time spent on jobs, in all.
    busy: Cell<Duration>,
    /// What that was at the end of the last piece.
    seen: Cell<Duration>,
}

impl Turns {
    /// Counts a job that took `time`.
    pub(crate) fn ran(&self, time: Duration) {
        self.busy.set(self.busy.get() + time);
    }

    /// Begins a piece.
    pub(crate) fn begin(&self) -> Turn<'_> {
        self.begin_longer(0)
    }

    /// Begins a piece that takes `times` the time of the others' jobs, if
    /// `times` is not 0: for work that must get ahead of them.
    pub(crate) fn begin_longer(&self, times: u32) -> Turn<'_> {
        let others = self.busy.get().saturating_sub(self.seen.get());
        let part = others / OTHERS_PARTS;
        Turn {
            turns: self,
            began: Instant::now(),
            time: part.max(others.saturating_mul(times)).clamp(LEAST, MOST),
        }
    }
}

/// A piece of work that runs.
pub(crate) struct Turn<'a> {
    turns: &'a Turns,
    began: Instant,
    time: Duration,
}

impl Turn<'_> {
    /// Whether it is time for the next job.
    pub(crate) fn is_over(&self) -> bool {
        self.began.elapsed() >= self.time
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        // Its own time is counted when the job it belongs to has ended.
        let t = self.turns;
        t.seen.set(t.busy.get() + self.began.elapsed());
    }
}

/// So many new pages of old versions make a collection worth its while.
const PAGES_WORTH: u64 = 128;

/// Each piece pays this part of what is owed, whatever time it takes.
const OWED_PARTS: u64 = 8;

/// Collects the versions of changed records that no snapshot needs any
/// more, a piece after each job.
///
/// It used to be done in full before every checkpoint. After a snapshot was
/// held for long, as by a backup beside an import, that could be gigabytes,
/// and every request waited for a minute or more.
pub(crate) struct Cleaning {
    turns: Turns,
    /// [`Database::undo_pages_begun`] at the last piece.
    seen: Cell<u64>,
    /// Whether there was more to collect at the end of the last piece.
    going: Cell<bool>,
    /// Pages to collect because others were begun since this went on, so
    /// that they do not pile up when the time of the pieces is too short.
    owed: Cell<u64>,
}

impl Cleaning {
    /// For a database just opened: what the last run left is looked for
    /// first.
    pub(crate) fn new() -> Self {
        Self {
            turns: Turns::default(),
            seen: Cell::new(0),
            going: Cell::new(true),
            owed: Cell::new(0),
        }
    }

    /// Counts a job that took `time`.
    pub(crate) fn ran(&self, time: Duration) {
        self.turns.ran(time);
    }

    /// Whether the last piece left something to collect.
    pub(crate) fn is_going(&self) -> bool {
        self.going.get()
    }

    /// Looks for something to collect with the next piece, even if little
    /// changed since the last one: a snapshot may have been dropped.
    pub(crate) fn look(&self) {
        self.going.set(true);
    }

    /// Collects a piece, if there is something to collect.
    pub(crate) async fn piece<F: urdr_io::Fs + Clone>(
        &self,
        db: &Database<F>,
    ) -> Result<(), EngineError> {
        let begun = db.undo_pages_begun();
        let new = begun.saturating_sub(self.seen.get());
        if !self.going.get() && new < PAGES_WORTH {
            return Ok(());
        }
        self.seen.set(begun);
        // A little more than what comes, a part of it with each piece: one
        // big job must not make this one long.
        let owed = self.owed.get() + new + new / 4;
        let turn = self.turns.begin();
        let stats = db
            .collect_garbage_until(|freed| freed >= owed / OWED_PARTS && turn.is_over())
            .await;
        // Nothing is owed for what a snapshot still needs.
        let more = stats.as_ref().is_ok_and(|s| s.more);
        self.going.set(more);
        let freed = stats.as_ref().map_or(0, |s| s.undo_pages_freed);
        self.owed
            .set(if more { owed.saturating_sub(freed) } else { 0 });
        stats.map(|_| ()).map_err(txn_error)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Pieces grow with the jobs of others, and get their share.
    #[test]
    fn a_piece_takes_a_quarter_of_what_others_took() {
        let turns = Turns::default();
        assert_eq!(turns.begin().time, LEAST);
        turns.ran(LEAST);
        // Its own time does not count.
        assert_eq!(turns.begin().time, LEAST);
        turns.ran(Duration::from_millis(200));
        turns.ran(Duration::from_millis(200));
        let time = turns.begin().time;
        assert!(time > Duration::from_millis(98) && time <= Duration::from_millis(100));
        turns.ran(Duration::from_millis(100));
        let time = turns.begin_longer(2).time;
        assert!(time > Duration::from_millis(198) && time <= Duration::from_millis(200));
        turns.ran(Duration::from_secs(5));
        assert_eq!(turns.begin().time, MOST);
    }

    /// What a snapshot held back is collected in pieces after it was
    /// dropped, while changes go on, and all of it in the end.
    #[test]
    fn versions_held_back_are_collected_in_pieces() {
        let dir = tempfile::tempdir().unwrap();
        let fs = urdr_io::PoolFs::new(1).unwrap();
        crate::worker::block_on(async {
            let db = Database::create(&fs, dir.path(), [7; 16], urdr_txn::DbConfig::default())
                .await
                .unwrap();
            let tree = urdr_txn::VTree::named(&db, "t").await.unwrap();
            let change = |n: u32| {
                let (db, tree) = (&db, &tree);
                async move {
                    let txn = db.begin().await.unwrap();
                    for k in 0..200u32 {
                        let key = (k + n % 3).to_be_bytes();
                        tree.put(&txn, &key, &[n as u8; 900]).await.unwrap();
                    }
                    txn.commit().await.unwrap();
                }
            };
            let cleaning = Cleaning::new();
            let old = db.snapshot();
            for n in 0..200 {
                change(n).await;
                cleaning.piece(&db).await.unwrap();
                assert!(!cleaning.is_going(), "the snapshot needs everything");
            }
            let held = db.undo_pages_begun();
            assert!(held > 1000, "{held}");
            drop(old);
            cleaning.look();
            let mut pieces = 0;
            while cleaning.is_going() {
                // Beside changes at first, then alone.
                if pieces < 20 {
                    change(pieces).await;
                    cleaning.ran(Duration::from_millis(1));
                }
                cleaning.piece(&db).await.unwrap();
                pieces += 1;
            }
            assert!(pieces > 3, "{pieces}");
            assert!(db.collect_garbage().await.unwrap().undo_pages_left <= 1);
        });
    }
}
