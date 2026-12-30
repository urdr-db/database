//! Checking a database's indexes on request (work package U-09, decision
//! `index-check`).
//!
//! Every search answer comes from an index, so an index that no longer
//! says what the documents say gives wrong answers without an error. The
//! check reads every document and every index entry and compares them
//! ([`urdr_catalog::IndexCheck`]); it changes nothing.
//!
//! The database's thread only reads, a piece in each job, as long as a
//! backup's ([`crate::turns`]), always in the snapshot taken at the start;
//! the thread that asked decodes and compares. So requests go on beside
//! it, writes too, and the check does not see what they change. Its
//! snapshot ends with the database's thread, so a compaction waits for a
//! check as it does for a long query.
//!
//! A check holds several documents in memory at once, one on each of its
//! threads, and no limit on queries counts them. So one check runs at a
//! time in the whole server, and the others wait for it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use urdr_catalog::{CheckPiece, IndexCheck, IndexReport};
use urdr_security::access::Action;

use crate::resources::{Resources, catalog_error, storage_error};
use crate::run::cancelled;
use crate::worker::{Ctx, Worker};
use crate::{CancelToken, EngineError, ErrorCode, Session};

/// The checks a database's thread reads for, by number.
#[derive(Default)]
pub(crate) struct OpenChecks {
    open: RefCell<HashMap<u64, IndexCheck>>,
}

impl OpenChecks {
    /// Whether no check is running.
    pub(crate) fn is_empty(&self) -> bool {
        self.open.borrow().is_empty()
    }
}

/// A running check. Dropping it lets go of its snapshot.
struct Reading<'a> {
    worker: &'a Worker,
    id: u64,
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        let id = self.id;
        // Nobody waits for it: the thread may be busy, or stopped.
        let _ = self.worker.ask(move |ctx| {
            Box::pin(async move {
                drop(ctx.checks.open.borrow_mut().remove(&id));
                Ok(())
            })
        });
    }
}

type Answer = mpsc::Receiver<Result<CheckPiece, EngineError>>;

impl Reading<'_> {
    /// Asks for the next piece.
    fn ask(&self) -> Result<Answer, EngineError> {
        self.worker.check_goes_on()?;
        let id = self.id;
        self.worker
            .ask(move |ctx| Box::pin(async move { read(ctx, id).await }))
    }
}

/// Reads the next piece of check `id`, on the database's thread.
async fn read(ctx: &Ctx, id: u64) -> Result<CheckPiece, EngineError> {
    let turn = ctx.turns.begin();
    // Taken out while it reads, so that no borrow is held across an await.
    let taken = ctx.checks.open.borrow_mut().remove(&id);
    let mut check = taken.ok_or_else(|| storage_error("the check was given up"))?;
    let piece = ctx
        .catalog
        .check_next(&mut check, || turn.is_over())
        .await
        .map_err(catalog_error)?;
    ctx.checks.open.borrow_mut().insert(id, check);
    Ok(piece)
}

/// Checks the indexes of the database of `worker`.
fn check(worker: &Worker, cancel: &CancelToken) -> Result<IndexReport, EngineError> {
    let (id, mut checker) = worker.call(|ctx| {
        Box::pin(async move {
            // No number comes twice, as for a copy.
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let (check, checker) = ctx
                .catalog
                .begin_index_check(None)
                .await
                .map_err(catalog_error)?;
            ctx.checks.open.borrow_mut().insert(id, check);
            Ok((id, checker))
        })
    })?;
    let reading = Reading { worker, id };
    let mut asked = reading.ask()?;
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let piece = asked
            .recv()
            .map_err(|_| storage_error("the database was closed while it was checked"))??;
        if piece.is_last() {
            checker.take(piece).map_err(catalog_error)?;
            drop(reading);
            return checker.finish().map_err(catalog_error);
        }
        // The next piece is read while this one is compared.
        asked = reading.ask()?;
        checker.take(piece).map_err(catalog_error)?;
    }
}

impl Resources {
    pub(crate) fn check_indexes(
        &self,
        user: &str,
        name: &str,
        cancel: &CancelToken,
    ) -> Result<IndexReport, EngineError> {
        crate::names::database(name)?;
        // It reads every document and names those with a problem, whoever
        // may read them, so it needs what compacting does.
        if !self.access().allowed(user, &Action::DropDatabase(name)) {
            return Err(EngineError::new(
                ErrorCode::PERM0001,
                format!(
                    "user {user} may not check the indexes of database {name}: \
                     that needs manage on it"
                ),
            ));
        }
        // Taken before the database is looked up, so that a check in line
        // keeps none open.
        let _running = self.checking.take(None, cancel)?;
        check(&*self.worker(name)?, cancel)
    }
}

impl Session {
    /// Checks every index of a database: reads every document, works out
    /// the index entries it should have, and compares them with those
    /// stored (decision `index-check`). Changes nothing. In a sound
    /// database the report has no problems. It covers the database as it
    /// was when the check began; other requests go on meanwhile. One check
    /// runs at a time in the whole engine; another waits for it to end.
    /// Needs `manage` on the database.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `manage`, `urdr:RES0001` if the database
    /// does not exist, `urdr:CANC0001` if `cancel` was cancelled,
    /// `urdr:STOR0001` if the storage failed.
    pub fn check_indexes(
        &self,
        name: &str,
        cancel: &CancelToken,
    ) -> Result<IndexReport, EngineError> {
        self.engine
            .resources
            .check_indexes(&self.user, name, cancel)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use std::sync::Arc;

    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;

    use super::*;
    use crate::{Engine, StoreMode};

    fn open_checks(worker: &Worker) -> usize {
        worker
            .call(|ctx| Box::pin(async move { Ok(ctx.checks.open.borrow().len()) }))
            .unwrap()
    }

    /// A check given up lets go of its snapshot, and one that runs keeps
    /// the database's files where they are.
    #[test]
    fn a_check_given_up_leaves_nothing_open() {
        let dir = tempfile::tempdir().unwrap();
        let access = AccessControl::in_memory(ScramCredential::new("a password", 4096).unwrap());
        let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
        let a = engine.session("admin");
        a.create_database("d").unwrap();
        a.create_collection("d", "c").unwrap();
        a.store_document("d", "c/x.xml", StoreMode::Upsert, b"<r/>".to_vec())
            .unwrap();
        assert!(
            a.check_indexes("d", &CancelToken::new())
                .unwrap()
                .problems
                .is_empty()
        );
        let worker = engine.resources.worker("d").unwrap();
        assert_eq!(open_checks(&worker), 0);
        let id = u64::MAX;
        worker
            .call(move |ctx| {
                Box::pin(async move {
                    let (check, _) = ctx.catalog.begin_index_check(None).await.unwrap();
                    ctx.checks.open.borrow_mut().insert(id, check);
                    Ok(())
                })
            })
            .unwrap();
        let reading = Reading {
            worker: &worker,
            id,
        };
        reading.ask().unwrap().recv().unwrap().unwrap();
        assert_eq!(open_checks(&worker), 1);
        drop(reading);
        assert_eq!(open_checks(&worker), 0);
        a.compact_database("d").unwrap();
    }

    /// Any number of checks asked for together hold the memory of one: the
    /// others wait, hold nothing, and can be cancelled in line.
    #[test]
    fn one_check_runs_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let access = AccessControl::in_memory(ScramCredential::new("a password", 4096).unwrap());
        let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
        let a = engine.session("admin");
        for name in ["d", "other"] {
            a.create_database(name).unwrap();
        }
        let running = engine
            .resources
            .checking
            .take(None, &CancelToken::new())
            .unwrap();
        let given_up = CancelToken::new();
        std::thread::scope(|s| {
            let cancelled = s.spawn(|| a.check_indexes("d", &given_up));
            let waiting =
                ["d", "other"].map(|name| s.spawn(|| a.check_indexes(name, &CancelToken::new())));
            // Long enough for a check of an empty database to end.
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(!cancelled.is_finished());
            assert!(waiting.iter().all(|w| !w.is_finished()));
            assert_eq!(open_checks(&engine.resources.worker("d").unwrap()), 0);
            given_up.cancel();
            let e = cancelled.join().unwrap().unwrap_err();
            assert_eq!(e.code, ErrorCode::CANC0001);
            // One who may not check is told so at once.
            let nobody = engine.session("nobody");
            let e = nobody.check_indexes("d", &CancelToken::new()).unwrap_err();
            assert_eq!(e.code, ErrorCode::PERM0001);
            drop(running);
            for w in waiting {
                assert!(w.join().unwrap().unwrap().problems.is_empty());
            }
        });
    }
}
