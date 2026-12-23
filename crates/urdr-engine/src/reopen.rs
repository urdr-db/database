//! Opening a database again while the engine runs, after its disk was full
//! or its thread ended.
//!
//! A log that could not be flushed takes nothing more until the database is
//! opened again ([`urdr_txn`] recovers from what reached the disk). Without
//! this module that took a restart of the server, long after somebody had
//! made room on the disk. It is done by the request that finds the database
//! failed; a database that works is never checked beyond one flag.
//!
//! A failed disk is left alone: what it still holds is not known, and an
//! administrator should look at it first.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::disk_reserve::free_space;
use crate::error::EngineError;
use crate::names;
use crate::resources::{Entry, Resources, not_found, storage_error, unavailable};
use crate::worker::{Failure, Open, Worker};

/// How long after one try a request tries again. Opening a damaged
/// database reads its log each time.
const RETRY_AFTER: Duration = Duration::from_secs(30);

impl Resources {
    /// The thread of database `name`, which has failed or could not be
    /// opened, after trying to open it again if that may help. One whose
    /// disk is still full, or failed, is returned as it is: it can be read.
    ///
    /// # Errors
    /// `urdr:RES0001` if there is no such database, `urdr:STOR0001` if it
    /// cannot be opened.
    pub(crate) fn reopen(&self, name: &str) -> Result<Arc<Worker>, EngineError> {
        // One at a time. Requests that come while it runs wait here, and
        // then find the database open.
        let mut tried = self.reopening.lock().unwrap_or_else(|e| e.into_inner());
        let entry = self
            .lock()
            .get(name)
            .cloned()
            .ok_or_else(|| not_found("database", name))?;
        let dir = self.root().join(names::directory(name)?);
        let old = match entry {
            Entry::Open(worker) => match worker.failure() {
                None | Some(Failure::Disk) => return Ok(worker),
                // Nor is it tried if the system does not say what is free.
                Some(Failure::DiskFull { needs })
                    if free_space(&dir).is_none_or(|free| free < needs) =>
                {
                    return Ok(worker);
                }
                Some(Failure::DiskFull { .. } | Failure::Stopped) => Some(worker),
            },
            Entry::Unavailable(_) => None,
        };
        if tried.get(name).is_some_and(|t| t.elapsed() < RETRY_AFTER) {
            return old.ok_or_else(|| unavailable(name));
        }
        tried.insert(name.to_owned(), Instant::now());
        // The files must be closed before they are opened again, and
        // nobody may use the old thread meanwhile.
        let waiting = Entry::Unavailable(storage_error("it is being opened again"));
        self.lock().insert(name.to_owned(), waiting);
        if let Some(worker) = old {
            worker.stop();
            self.documents.forget(worker.incarnation);
        }
        match self.start(&dir, Open::Existing) {
            Ok(worker) => {
                tracing::info!("database {name} was opened again and works");
                let worker = Arc::new(worker);
                self.lock()
                    .insert(name.to_owned(), Entry::Open(Arc::clone(&worker)));
                Ok(worker)
            }
            Err(e) => {
                tracing::error!("database {name} is unavailable: {e}");
                self.lock().insert(name.to_owned(), Entry::Unavailable(e));
                Err(unavailable(name))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::{AccessControl, OpenOptions, ScramCredential, StoreMode};

    const A: &str = "admin";

    fn setup() -> (tempfile::TempDir, Resources) {
        let dir = tempfile::tempdir().unwrap();
        let admin = ScramCredential::new("password", 4096).unwrap();
        let access = Arc::new(AccessControl::in_memory(admin));
        let r = Resources::open(dir.path(), access, &OpenOptions::default()).unwrap();
        r.create_database(A, "d").unwrap();
        r.create_collection(A, "d", "c").unwrap();
        store(&r, "c/a.xml").unwrap();
        (dir, r)
    }

    fn store(r: &Resources, path: &str) -> Result<(), EngineError> {
        r.store_document(A, "d", path, StoreMode::Create, b"<a/>".to_vec(), None)
            .map(drop)
    }

    fn open_worker(r: &Resources) -> Arc<Worker> {
        match r.lock().get("d") {
            Some(Entry::Open(w)) => Arc::clone(w),
            other => panic!("{other:?}"),
        }
    }

    /// Lets the next request try again at once.
    fn forget_last_try(r: &Resources) {
        r.reopening.lock().unwrap().clear();
    }

    /// Ends the thread of `d` the way a bug in a job would.
    fn end_thread(r: &Resources) {
        let worker = open_worker(r);
        let ended = worker.call(|_| Box::pin(async { panic!("a job that panics, for the test") }));
        let _: EngineError = Result::<(), _>::unwrap_err(ended);
        // The caller hears of it just before the thread has ended.
        while worker.failure().is_none() {
            std::thread::yield_now();
        }
        assert_eq!(worker.failure(), Some(Failure::Stopped));
    }

    #[test]
    fn a_database_whose_disk_was_full_is_opened_again_once_there_is_room() {
        let (_dir, r) = setup();
        let old = open_worker(&r);
        old.fail(Failure::DiskFull { needs: u64::MAX });
        // Still full: left as it is, so it can be read.
        assert!(Arc::ptr_eq(&r.worker("d").unwrap(), &old));
        r.document(A, "d", "c/a.xml").unwrap();
        assert_eq!(r.writable(), [("d".to_owned(), false)]);
        drop(old);

        r.lock().remove("d");
        let dir = r.root().join("d");
        let full = Arc::new(r.start(&dir, Open::Existing).unwrap());
        full.fail(Failure::DiskFull { needs: 1 });
        let before = full.incarnation;
        r.lock().insert("d".into(), Entry::Open(full));
        // Many requests find it at once; one opens it and all go on.
        std::thread::scope(|s| {
            for i in 0..8 {
                let r = &r;
                s.spawn(move || store(r, &format!("c/{i}.xml")).unwrap());
            }
        });
        let now = open_worker(&r);
        assert_ne!(now.incarnation, before);
        assert_eq!(now.failure(), None);
        assert_eq!(r.writable(), [("d".to_owned(), true)]);
        r.document(A, "d", "c/a.xml").unwrap();
    }

    #[test]
    fn a_database_whose_disk_failed_is_left_alone() {
        let (_dir, r) = setup();
        let old = open_worker(&r);
        old.fail(Failure::Disk);
        assert!(Arc::ptr_eq(&r.worker("d").unwrap(), &old));
        r.document(A, "d", "c/a.xml").unwrap();
    }

    #[test]
    fn a_database_whose_thread_ended_is_opened_again_but_not_at_every_request() {
        let (_dir, r) = setup();
        end_thread(&r);
        r.document(A, "d", "c/a.xml").unwrap();
        store(&r, "c/b.xml").unwrap();

        // Ending again right away: it waits before the next try.
        end_thread(&r);
        store(&r, "c/c.xml").unwrap_err();
        store(&r, "c/c.xml").unwrap_err();
        forget_last_try(&r);
        store(&r, "c/c.xml").unwrap();
    }

    #[test]
    fn a_database_that_could_not_be_opened_is_tried_again() {
        let (_dir, r) = setup();
        end_thread(&r);
        let file = r.root().join("d/data.urdr");
        let away = r.root().join("d/data.urdr.away");
        std::fs::rename(&file, &away).unwrap();
        let e = store(&r, "c/b.xml").unwrap_err();
        assert!(e.message.contains("unavailable"), "{}", e.message);
        assert_eq!(r.unavailable().len(), 1);
        assert_eq!(r.writable(), [("d".to_owned(), false)]);

        std::fs::rename(&away, &file).unwrap();
        store(&r, "c/b.xml").unwrap_err();
        forget_last_try(&r);
        store(&r, "c/b.xml").unwrap();
        r.document(A, "d", "c/a.xml").unwrap();
        assert!(r.unavailable().is_empty());
    }

    /// A transaction that was open when its database failed is gone, and
    /// does not become somebody else's.
    #[test]
    fn a_transaction_does_not_survive_and_is_not_mixed_up() {
        let (_dir, r) = setup();
        let begin = |r: &Resources| {
            r.worker("d")
                .unwrap()
                .call(|ctx| Box::pin(crate::txns::begin(ctx, A, Duration::from_secs(60))))
                .unwrap()
        };
        let old = begin(&r);
        end_thread(&r);
        let new = begin(&r);
        assert_ne!(old, new);
        let ended = r
            .worker("d")
            .unwrap()
            .call(move |ctx| Box::pin(crate::txns::finish(ctx, old, A, true)));
        assert_eq!(ended.unwrap_err().code.local_name, "TXN0003");
    }
}
