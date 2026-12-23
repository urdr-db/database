//! Checkpoints that are written while the database's thread runs jobs
//! (decision `checkpoints-beside-jobs`).
//!
//! A checkpoint writes every page changed since the last one, hundreds of
//! megabytes beside an import. It used to be one step between two jobs, and
//! every request waited for it. Nearly all of that time the thread waited
//! for the disk. Now the checkpoint is a task of its own: it goes on
//! whenever a job waits for the disk, and between jobs. The buffer manager
//! and the log are made for that: a page that changes while it is written
//! logs its image first, as after any checkpoint's start.

use std::cell::{Cell, RefCell};
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use urdr_io::Fs;
use urdr_txn::{Database, TxnError};

use crate::turns::Turns;

/// A database's thread begins a checkpoint once this much was logged since
/// the last one began, which keeps crash recovery short. Not much less: the first change to each page after a checkpoint logs the whole
/// page, so frequent checkpoints multiply the log (decision 62: every 64 MB
/// made a bulk load three times slower).
pub(crate) const LOG_BYTES: u64 = 256 * 1024 * 1024;

type Running = Pin<Box<dyn Future<Output = Result<(), TxnError>>>>;

/// The checkpoint that runs, if one does.
#[derive(Default)]
pub(crate) struct Checkpoints {
    running: RefCell<Option<Running>>,
    /// How the last one ended, until somebody asked.
    ended: RefCell<Option<Result<(), TxnError>>>,
    turns: Turns,
    going: Cell<bool>,
}

impl Checkpoints {
    /// Whether one runs.
    pub(crate) fn is_going(&self) -> bool {
        self.going.get()
    }

    /// How the last checkpoint ended, once for each. A failed one is safe
    /// to skip: the log still holds every change, and the next one tries
    /// again.
    pub(crate) fn ended(&self) -> Option<Result<(), TxnError>> {
        self.ended.take()
    }

    /// Counts a job that took `time`.
    pub(crate) fn ran(&self, time: Duration) {
        self.turns.ran(time);
    }

    /// Begins one if none runs and at least `log` bytes were logged since
    /// the last one began.
    pub(crate) fn begin_after<F: Fs + Clone + 'static>(&self, db: &Database<F>, log: u64) {
        if self.is_going() || db.log_since_checkpoint() < log {
            return;
        }
        let db = db.clone();
        *self.running.borrow_mut() = Some(Box::pin(async move { db.write_checkpoint().await }));
        self.going.set(true);
    }

    /// Lets it go on as far as it can without waiting.
    fn poll(&self, cx: &mut Context<'_>) {
        let mut running = self.running.borrow_mut();
        if let Some(r) = running.as_mut()
            && let Poll::Ready(ended) = r.as_mut().poll(cx)
        {
            *running = None;
            self.ended.replace(Some(ended));
            self.going.set(false);
        }
    }

    /// Runs `job`, and the checkpoint whenever the job waits.
    pub(crate) async fn beside<T>(&self, job: impl Future<Output = T>) -> T {
        let mut job = std::pin::pin!(job);
        poll_fn(|cx| {
            let polled = job.as_mut().poll(cx);
            if polled.is_pending() {
                self.poll(cx);
            }
            polled
        })
        .await
    }

    /// Goes on after a job: without waiting, or for a turn when so much was
    /// logged meanwhile that the checkpoint must get ahead. Begins one once
    /// `due` bytes were logged: [`LOG_BYTES`], or less.
    pub(crate) async fn after_job<F: Fs + Clone + 'static>(&self, db: &Database<F>, due: u64) {
        self.begin_after(db, due);
        if !self.is_going() {
            return;
        }
        // Its first step notes where it begins.
        poll_fn(|cx| {
            self.poll(cx);
            Poll::Ready(())
        })
        .await;
        let logged = db.log_since_checkpoint();
        if logged >= due / 4 * 3 {
            self.go_on(logged >= due * 2).await;
        } else {
            // Time that was not needed is not saved up for one long turn.
            drop(self.turns.begin());
        }
    }

    /// Goes on while there are no jobs, until something wakes the thread: a
    /// page is written, or a job came.
    pub(crate) async fn until_woken(&self) {
        let mut waited = false;
        poll_fn(|cx| {
            self.poll(cx);
            if !self.is_going() || std::mem::replace(&mut waited, true) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }

    /// Goes on for a turn, or to the end.
    pub(crate) async fn go_on(&self, to_end: bool) {
        let turn = self.turns.begin();
        poll_fn(|cx| {
            self.poll(cx);
            if !self.is_going() || !to_end && turn.is_over() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::collections::BTreeMap;

    use urdr_txn::{DbConfig, VTree};

    use super::*;
    use crate::worker::block_on;

    /// A checkpoint ends while jobs go on, and what they changed meanwhile
    /// is there after the next start.
    #[test]
    fn a_checkpoint_goes_on_beside_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let fs = urdr_io::PoolFs::new(2).unwrap();
        block_on(async {
            let db = Database::create(&fs, dir.path(), [7; 16], DbConfig::default())
                .await
                .unwrap();
            let tree = VTree::named(&db, "t").await.unwrap();
            let model = RefCell::new(BTreeMap::new());
            let change = |from: u32, value: u8| {
                let (db, tree, model) = (&db, &tree, &model);
                async move {
                    let txn = db.begin().await.unwrap();
                    for k in 0..100u32 {
                        let key = (from + k * 7).to_be_bytes();
                        model.borrow_mut().insert(key, value);
                        tree.put(&txn, &key, &[value; 900]).await.unwrap();
                    }
                    txn.commit().await.unwrap();
                }
            };
            for n in 0..50 {
                change(n * 100, 1).await;
            }
            let checkpoints = Checkpoints::default();
            checkpoints.begin_after(&db, u64::MAX);
            assert!(!checkpoints.is_going());
            checkpoints.begin_after(&db, 1);
            assert!(checkpoints.is_going());
            let mut jobs = 0;
            while checkpoints.is_going() {
                checkpoints.beside(change(jobs * 100 % 5000, 2)).await;
                checkpoints.after_job(&db, LOG_BYTES).await;
                jobs += 1;
                assert!(jobs < 10_000, "the checkpoint does not end");
            }
            assert!(matches!(checkpoints.ended(), Some(Ok(()))));
            assert!(checkpoints.ended().is_none());
            // What the jobs logged counts for the next one.
            assert!(db.log_since_checkpoint() > 0);
            // Alone, with nothing else to log, it leaves nothing.
            checkpoints.begin_after(&db, 1);
            while checkpoints.is_going() {
                checkpoints.until_woken().await;
            }
            assert_eq!(db.log_since_checkpoint(), 0);
            change(0, 3).await;
            drop((checkpoints, tree, db));

            let db = Database::open(&fs, dir.path(), DbConfig::default())
                .await
                .unwrap();
            let tree = VTree::named(&db, "t").await.unwrap();
            let snapshot = db.snapshot();
            for (key, value) in model.into_inner() {
                let got = tree.get(&db, &snapshot, &key).await.unwrap();
                assert_eq!(got.unwrap()[0], value, "{key:?}");
            }
        });
    }
}
