//! Compaction on request and after big imports (decisions 77 and
//! `compaction-schedule`), beside other requests (decision
//! `online-compaction`).
//!
//! Compacting copies the database, packed, into fresh files that take the
//! place of the old ones. It used to be one job on the database's thread,
//! so every other request waited for about a minute per gigabyte of XML.
//! Now the copy is made like a backup's ([`crate::copies`]), a piece at a
//! time, while requests go on and change the database. What they change is
//! read again and put into the copy, round after round, until little is
//! missing. Then the copy waits for a quiet moment ([`Switch`]): the
//! database's thread hands over the last changes, this thread finishes the
//! copy with them, and the database is closed and opened again with the
//! new files. Only that holds other requests up.
//!
//! If no quiet moment comes for [`PATIENCE`], the copy is thrown away and
//! the database stays as it was.

use std::panic::resume_unwind;
use std::sync::{Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use urdr_catalog::PackedTo;
use urdr_io::PoolFs;
use urdr_security::access::Action;
use urdr_storage_api::PAGE_SIZE;
use urdr_txn::{CompactStats, CopyChanges, CopyWriter};

use crate::copies::Copy;
use crate::disk_reserve::CopyWatch;
use crate::resources::{Resources, storage_error, txn_error};
use crate::worker::{
    COMPACT_DIR, Switch, Switched, Worker, block_on, copy_pages, db_config, remove_copy,
};
use crate::{EngineError, ErrorCode, Session};

/// How long a finished copy waits for a moment when nobody is in the
/// middle of something that closing the database would end.
const PATIENCE: Duration = Duration::from_secs(600);

/// Terms packed between two looks at the clock.
const PACK_TERMS: usize = 8;

/// How long packing waits, in all, for open transactions to end. Packing
/// only makes the copy smaller, so after that the rest stays as it is.
const PACK_PATIENCE: Duration = Duration::from_secs(60);

/// Changes that may be missing in the copy when it takes the place of the
/// database, at first: putting them in takes some milliseconds. More when
/// that is not reached, so that a compaction ends beside someone who
/// changes a lot without a break.
const LAST_CHANGES: usize = 2000;

/// The most that may be missing: putting that in takes a few seconds, no
/// more than the checkpoints that so many changes cause.
const MOST_LAST_CHANGES: usize = 128_000;

/// After so many rounds in which the changes did not get fewer, catching up
/// goes no further.
const ROUNDS_NO_FEWER: u32 = 3;

/// Bytes of changes gathered before they are put into the copy.
const CHANGES_BYTES: usize = 128 * 1024 * 1024;

/// How long one [`Switch`] waits, before the changes made meanwhile are
/// put into the copy.
const SWITCH_WAIT: Duration = Duration::from_millis(250);

/// After waiting this long for a quiet moment, reads no longer fetch in
/// batches.
const HOLD_AFTER: Duration = Duration::from_secs(5);

/// The pause before asking again when nothing was waited for.
const ASK_AGAIN: Duration = Duration::from_millis(5);

/// What a compaction did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactReport {
    /// Records copied, over all trees.
    pub records: u64,
    /// Size of the data file before, in bytes.
    pub bytes_before: u64,
    /// Size of the data file after, in bytes.
    pub bytes_after: u64,
}

impl Resources {
    /// Compacts database `name`; the user needs `manage` on it, as for
    /// dropping it.
    pub(crate) fn compact_database(
        &self,
        user: &str,
        name: &str,
    ) -> Result<CompactReport, EngineError> {
        crate::names::database(name)?;
        if !self.may_compact(user, name) {
            return Err(EngineError::new(
                ErrorCode::PERM0001,
                format!("user {user} may not compact database {name}: that needs manage on it"),
            ));
        }
        let worker = self.worker(name)?;
        let stats = compact(&worker, &self.fs, self.cache_pages, PATIENCE)?;
        let bytes = |pages: u64| pages * PAGE_SIZE as u64;
        Ok(CompactReport {
            records: stats.records,
            bytes_before: bytes(stats.pages_before),
            bytes_after: bytes(stats.pages_after),
        })
    }

    /// Whether `user` may compact database `name`.
    pub(crate) fn may_compact(&self, user: &str, name: &str) -> bool {
        self.access().allowed(user, &Action::DropDatabase(name))
    }
}

/// Compacts the database of `worker` and waits for it. Someone who asks
/// while a compaction runs waits for that one, and then for their own,
/// unless another one that began after they asked has done it.
fn compact(
    worker: &Worker,
    fs: &PoolFs,
    cache_pages: usize,
    patience: Duration,
) -> Result<CompactStats, EngineError> {
    let asked = Instant::now();
    refuse_in_transaction(worker)?;
    let mut last = worker.compacting.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((began, stats)) = *last
        && began >= asked
    {
        return Ok(stats);
    }
    let began = Instant::now();
    pack_fulltext(worker)?;
    let stats = copy_and_switch(worker, fs, cache_pages, patience)?;
    *last = Some((began, stats));
    Ok(stats)
}

/// An open transaction may stay open for long, and most often it is the
/// caller's own: say so at once instead of copying for nothing.
fn refuse_in_transaction(worker: &Worker) -> Result<(), EngineError> {
    worker.call(|ctx| {
        Box::pin(async move {
            if ctx.txns.is_empty() {
                Ok(())
            } else {
                Err(storage_error(
                    "the database cannot be compacted while a transaction is open",
                ))
            }
        })
    })
}

/// Moves full-text postings into shared records, a few terms in each job,
/// so that the copy holds them packed (decision `fulltext-shared-records`).
/// Not while a transaction is open: it could then fail with a write
/// conflict because of the packing.
fn pack_fulltext(worker: &Worker) -> Result<(), EngineError> {
    let mut waited = Duration::ZERO;
    let mut at = Some(PackedTo::default());
    while let Some(from) = at {
        worker.check_goes_on()?;
        let again = from.clone();
        let packed = worker.call(move |ctx| {
            Box::pin(async move {
                if !ctx.txns.is_empty() {
                    return Ok(None);
                }
                let turn = ctx.turns.begin();
                ctx.catalog
                    .pack_fulltext_part(from, PACK_TERMS, || turn.is_over())
                    .await
                    .map(Some)
                    .map_err(|e| storage_error(e.to_string()))
            })
        })?;
        at = match packed {
            Some(next) => next,
            None if waited >= PACK_PATIENCE => None,
            None => {
                thread::sleep(ASK_AGAIN);
                waited += ASK_AGAIN;
                Some(again)
            }
        };
    }
    Ok(())
}

/// Copies the database and puts the copy in its place. Gives up when less
/// than half of what must stay free on the disk is left: the size of the
/// copy is not known before, because it leaves out what was deleted.
fn copy_and_switch(
    worker: &Worker,
    fs: &PoolFs,
    cache_pages: usize,
    patience: Duration,
) -> Result<CompactStats, EngineError> {
    let copy = Copy::begin_compaction(worker)?;
    let target = worker.dir().join(COMPACT_DIR);
    remove_copy(worker.dir())?;
    std::fs::create_dir(&target)
        .map_err(|e| storage_error(format!("{}: {e}", target.display())))?;
    let mut watch = CopyWatch::new(&target, worker.disk().bytes() / 2);
    let written = block_on(async {
        let config = db_config(copy_pages(cache_pages));
        let mut writer = copy.write(fs, &target, config, &mut watch).await?;
        catch_up(&copy, &mut writer, &mut watch, LAST_CHANGES)?;
        writer.write_out().await.map_err(txn_error)?;
        Ok(writer)
    });
    let ended =
        written.and_then(|writer| wait_and_switch(worker, &copy, writer, &mut watch, patience));
    match ended {
        Ok(Ended::Switched(stats)) => Ok(stats),
        // The database's thread has cleaned up, or the next start does.
        Ok(Ended::Failed(e)) => Err(e),
        Err(e) => {
            let _ = remove_copy(worker.dir());
            Err(e)
        }
    }
}

/// How the last step of a compaction ended.
enum Ended {
    Switched(CompactStats),
    Failed(EngineError),
}

/// Puts changes into the copy, round after round, until at most `most`
/// came during the last round, or until they do not get fewer any more
/// beside someone who changes a lot without a break. Returns how many it
/// put in.
///
/// A round takes all changes read since the last one began. In one go and
/// in key order, many go into the same pages, and what changed several
/// times goes in once: in small groups this was slower than the changes
/// came. The next ones are read by a thread of their own meanwhile.
fn catch_up(
    copy: &Copy<'_>,
    writer: &mut CopyWriter<PoolFs>,
    watch: &mut CopyWatch,
    most: usize,
) -> Result<usize, EngineError> {
    let gathered = Gathered::default();
    thread::scope(|scope| {
        let reader = scope.spawn(|| gathered.fill(copy));
        let mut put = 0;
        let mut fewest = usize::MAX;
        let mut no_fewer = 0;
        let written = loop {
            let Some((changes, left)) = gathered.take() else {
                break Ok(());
            };
            let came = changes.len() + left;
            put += changes.len();
            let room = watch.copying(changes.bytes());
            if let Err(e) = room.and_then(|()| block_on(writer.apply(changes))) {
                break Err(txn_error(e));
            }
            if came < fewest / 4 * 3 {
                fewest = came;
                no_fewer = 0;
            } else {
                no_fewer += 1;
            }
            if came <= most || no_fewer == ROUNDS_NO_FEWER {
                gathered.stop();
            }
        };
        gathered.stop();
        let read = reader.join().unwrap_or_else(|p| resume_unwind(p));
        written.and(read).map(|()| put)
    })
}

/// Changes read for a copy and not put into it yet.
#[derive(Default)]
struct Gathered {
    now: Mutex<Gathering>,
    changed: Condvar,
}

#[derive(Default)]
struct Gathering {
    changes: CopyChanges,
    /// Changes not read yet when the last ones were.
    left: usize,
    /// Whether something was read since the last [`Gathered::take`].
    read: bool,
    /// Whether to read no more.
    stop: bool,
    /// Whether nothing is read any more.
    done: bool,
}

impl Gathered {
    fn lock(&self) -> MutexGuard<'_, Gathering> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, now: MutexGuard<'a, Gathering>) -> MutexGuard<'a, Gathering> {
        self.changed.wait(now).unwrap_or_else(|e| e.into_inner())
    }

    /// Reads changes until told to stop. No more than [`CHANGES_BYTES`]
    /// wait to be taken.
    fn fill(&self, copy: &Copy<'_>) -> Result<(), EngineError> {
        let _done = Done(self);
        loop {
            let read = copy.changes()?;
            let mut now = self.lock();
            now.changes.add(read.changes);
            now.left = read.left;
            now.read = true;
            self.changed.notify_all();
            // When all is read, the next look waits until that is put in.
            while !now.stop && now.read && (now.left == 0 || now.changes.bytes() >= CHANGES_BYTES) {
                now = self.wait(now);
            }
            if now.stop {
                return Ok(());
            }
        }
    }

    /// Takes what was read, and how much was not read yet. Waits for
    /// something to be read; `None` when nothing comes any more.
    fn take(&self) -> Option<(CopyChanges, usize)> {
        let mut now = self.lock();
        while !now.read {
            if now.done {
                return None;
            }
            now = self.wait(now);
        }
        now.read = false;
        self.changed.notify_all();
        Some((std::mem::take(&mut now.changes), now.left))
    }

    fn stop(&self) {
        self.lock().stop = true;
        self.changed.notify_all();
    }
}

/// Says when dropped that nothing is read any more, however that ended.
struct Done<'a>(&'a Gathered);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.lock().done = true;
        self.0.changed.notify_all();
    }
}

/// Keeps the copy up to date until a quiet moment comes, and puts it in
/// place of the database then. An error means that the database goes on
/// and the copy is not needed.
fn wait_and_switch(
    worker: &Worker,
    copy: &Copy<'_>,
    mut writer: CopyWriter<PoolFs>,
    watch: &mut CopyWatch,
    patience: Duration,
) -> Result<Ended, EngineError> {
    let began = Instant::now();
    let mut most = LAST_CHANGES;
    let mut put = 0;
    loop {
        put += catch_up(copy, &mut writer, watch, most)?;
        if put > most && most == LAST_CHANGES {
            // Or the last step would have all of it to write. That is half
            // the copy's cache at most: beside someone who changes a lot,
            // more would come while it is written than that saves.
            block_on(writer.write_out()).map_err(txn_error)?;
            put = catch_up(copy, &mut writer, watch, most)?;
        }
        let (changes_tx, changes_rx) = mpsc::sync_channel(1);
        let (copied_tx, copied_rx) = mpsc::sync_channel(1);
        let (outcome_tx, outcome_rx) = mpsc::sync_channel(1);
        worker.switch(Switch {
            copy: copy.id,
            until: Instant::now() + SWITCH_WAIT,
            most_changes: most,
            slow_changes: most == MOST_LAST_CHANGES,
            hold: began.elapsed() >= HOLD_AFTER,
            changes: changes_tx,
            copied: copied_rx,
            outcome: outcome_tx,
        })?;
        let stopped = || storage_error("the database was closed while it was compacted");
        // The channel closes without the changes if it is not time yet.
        if let Ok(changes) = changes_rx.recv() {
            let finished = block_on(async {
                writer.apply(changes).await?;
                writer.finish().await
            });
            let stats = finished.map(|files| {
                let stats = files.stats;
                let _ = copied_tx.send(files);
                stats
            });
            // Closed, so that the database's thread waits no longer.
            drop(copied_tx);
            return Ok(match (outcome_rx.recv(), stats) {
                (Ok(Switched::Done(old)), Ok(stats)) => {
                    old.free();
                    Ended::Switched(stats)
                }
                (_, Err(e)) => Ended::Failed(txn_error(e)),
                (Ok(Switched::Failed(e) | Switched::NotYet(e)), _) => Ended::Failed(e),
                (Ok(Switched::TooMany) | Err(_), _) => Ended::Failed(stopped()),
            });
        }
        match outcome_rx.recv() {
            Ok(Switched::NotYet(why)) => {
                if began.elapsed() >= patience {
                    return Err(EngineError::new(
                        why.code,
                        format!(
                            "{}, and there was no moment without for {} seconds; \
                             the database is as it was, so compact it again later",
                            why.message,
                            patience.as_secs()
                        ),
                    ));
                }
                thread::sleep(ASK_AGAIN);
            }
            Ok(Switched::TooMany) => {
                if began.elapsed() >= patience {
                    return Err(storage_error(format!(
                        "the database changed faster than the compaction could follow for {} \
                         seconds; it is as it was, so compact it again later",
                        patience.as_secs()
                    )));
                }
                most = (most * 4).min(MOST_LAST_CHANGES);
            }
            Ok(Switched::Failed(e)) => return Ok(Ended::Failed(e)),
            Ok(Switched::Done(_)) | Err(_) => return Ok(Ended::Failed(stopped())),
        }
    }
}

impl Session {
    /// Compacts a database: copies the newest version of every record,
    /// packed, into fresh files that replace the old ones, so the files
    /// shrink to what the data needs (decision 77). Other requests go on
    /// meanwhile and wait only for the moment the files are replaced
    /// (decision `online-compaction`). Needs `manage` on the database, and
    /// free disk space for the copy.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `manage`, `urdr:RES0001` if the database
    /// does not exist, `urdr:STOR0001` if the storage failed, if a
    /// transaction is open, or if for ten minutes there was no moment
    /// without a transaction or a long read; the database is then as it
    /// was.
    pub fn compact_database(&self, name: &str) -> Result<CompactReport, EngineError> {
        self.engine.resources.compact_database(&self.user, name)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::sync::Arc;

    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;

    use super::*;
    use crate::late::PinFor;
    use crate::{Engine, StoreMode};

    fn engine(dir: &std::path::Path) -> Engine {
        let access = AccessControl::in_memory(ScramCredential::new("a password", 4096).unwrap());
        let engine = Engine::open(dir.join("db"), Arc::new(access)).unwrap();
        let a = engine.session("admin");
        a.create_database("d").unwrap();
        a.create_collection("d", "c").unwrap();
        for n in 0..20 {
            store(&a, n);
        }
        engine
    }

    fn store(s: &Session, n: usize) {
        let path = format!("c/{n}.xml");
        s.store_document("d", &path, StoreMode::Upsert, b"<a>word</a>".to_vec())
            .unwrap();
    }

    /// Pins a snapshot as the result of a query does that is read slowly.
    fn pin(worker: &Worker) {
        worker
            .call(|ctx| {
                Box::pin(async move {
                    ctx.pins.open(ctx.db.snapshot(), PinFor::Results);
                    Ok(())
                })
            })
            .unwrap();
    }

    fn unpin(worker: &Worker) {
        worker
            .call(|ctx| {
                Box::pin(async move {
                    ctx.pins.expire_idle(Duration::ZERO);
                    Ok(())
                })
            })
            .unwrap();
    }

    /// Without a quiet moment a compaction gives up and leaves the
    /// database as it is; with one it goes through, with what was stored
    /// while it waited.
    #[test]
    fn a_compaction_waits_for_a_quiet_moment() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine(dir.path());
        let a = engine.session("admin");
        let worker = engine.resources.worker("d").unwrap();
        let compact = |patience| super::compact(&worker, &engine.resources.fs, 1024, patience);
        let copying = || worker.dir().join(COMPACT_DIR).exists();

        pin(&worker);
        let e = compact(Duration::from_millis(300)).unwrap_err();
        assert_eq!(e.code, ErrorCode::STOR0001, "{e:?}");
        assert!(e.message.contains("still being read"), "{e:?}");
        assert!(!copying());
        store(&a, 20);

        std::thread::scope(|scope| {
            let compacted = scope.spawn(|| compact(Duration::from_secs(60)));
            while !copying() {
                thread::sleep(Duration::from_millis(1));
            }
            for n in 21..200 {
                store(&a, n);
            }
            a.delete_document("d", "c/3.xml").unwrap();
            assert!(!compacted.is_finished());
            unpin(&worker);
            assert!(compacted.join().unwrap().unwrap().records > 0);
        });
        assert!(!copying());
        assert_eq!(a.list("d", "c").unwrap().len(), 199);
        store(&a, 200);
        drop((a, worker, engine));
        let access = AccessControl::in_memory(ScramCredential::new("a password", 4096).unwrap());
        let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
        assert_eq!(engine.session("admin").list("d", "c").unwrap().len(), 200);
    }

    /// Dropping a database ends its compaction, and leaves no file.
    #[test]
    fn dropping_a_database_ends_its_compaction() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine(dir.path());
        let a = engine.session("admin");
        let worker = engine.resources.worker("d").unwrap();
        pin(&worker);
        std::thread::scope(|scope| {
            let compacted = scope.spawn(|| a.compact_database("d"));
            while !worker.dir().join(COMPACT_DIR).exists() {
                thread::sleep(Duration::from_millis(1));
            }
            a.drop_database("d").unwrap();
            assert!(compacted.join().unwrap().is_err());
        });
        assert!(!worker.dir().exists());
        a.create_database("d").unwrap();
    }
}
