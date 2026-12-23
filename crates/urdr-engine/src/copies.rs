//! Copying a database while it goes on (decision `copy-in-pieces`).
//!
//! A backup used to be one job on the database's thread, so every other
//! request waited until the whole copy was written: about a minute for a
//! gigabyte of XML. Now the thread only reads the records, for about
//! [`READ_TIME`] in one job, and the thread that asked for the backup
//! writes them into the copy. Other callers' jobs run between two reads.
//!
//! The database's thread keeps the reader ([`OpenCopies`]), whose snapshot
//! makes every piece show the same moment. While one is open no index is
//! rebuilt ([`when_not_copied`]) and no compaction runs, because both
//! would take the records away from under the snapshot.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use urdr_io::PoolFs;
use urdr_txn::{CompactStats, CopyPiece, CopyReader, CopyWriter, DbConfig};

use crate::error::EngineError;
use crate::resources::{storage_error, txn_error};
use crate::worker::{Ctx, LocalFuture, Worker, block_on};

/// How long one job reads records before the next caller's job runs. Long
/// enough that a copy spends little on switching threads, short enough
/// that a request that waits for one hardly notices.
const READ_TIME: Duration = Duration::from_millis(2);

/// Bytes of records read between two looks at the clock.
const READ_SLICE: usize = 64 * 1024;

/// Bytes of records one job reads at most: the copy's thread holds what
/// two jobs read.
const READ_BYTES: usize = 4 * 1024 * 1024;

/// The copies being read on a database's thread.
#[derive(Default)]
pub(crate) struct OpenCopies {
    open: RefCell<HashMap<u64, CopyReader<PoolFs>>>,
    next: Cell<u64>,
    /// Callers waiting until no copy is being read.
    waiting: RefCell<Vec<mpsc::SyncSender<()>>>,
}

impl OpenCopies {
    /// Whether no copy is being read.
    pub(crate) fn is_empty(&self) -> bool {
        self.open.borrow().is_empty()
    }

    fn put(&self, id: u64, reader: CopyReader<PoolFs>) {
        self.open.borrow_mut().insert(id, reader);
    }

    /// Ends copy `id`, if it is still being read.
    fn close(&self, id: u64) {
        drop(self.open.borrow_mut().remove(&id));
        if self.is_empty() {
            for w in self.waiting.borrow_mut().drain(..) {
                let _ = w.send(());
            }
        }
    }
}

/// What one job read of a copy.
struct Read {
    pieces: Vec<CopyPiece>,
    /// Whether that was all; the reader is closed then.
    done: bool,
}

/// A copy being read. Dropping it lets go of the reader.
struct Copy<'a> {
    worker: &'a Worker,
    id: u64,
    database_id: [u8; 16],
    pages: u64,
}

impl Drop for Copy<'_> {
    fn drop(&mut self) {
        let id = self.id;
        // Nobody waits for it: the thread may be busy, or stopped.
        let _ = self.worker.ask(move |ctx| {
            Box::pin(async move {
                ctx.copies.close(id);
                Ok(())
            })
        });
    }
}

impl<'a> Copy<'a> {
    fn begin(worker: &'a Worker) -> Result<Self, EngineError> {
        let (id, database_id, pages) = worker.call(|ctx| {
            Box::pin(async move {
                let reader = ctx.db.begin_copy().await.map_err(txn_error)?;
                let id = ctx.copies.next.get() + 1;
                ctx.copies.next.set(id);
                let about = (id, reader.database_id(), reader.pages());
                ctx.copies.put(id, reader);
                Ok(about)
            })
        })?;
        Ok(Self {
            worker,
            id,
            database_id,
            pages,
        })
    }

    /// Asks for the next pieces.
    fn ask(&self) -> Result<mpsc::Receiver<Result<Read, EngineError>>, EngineError> {
        let id = self.id;
        self.worker
            .ask(move |ctx| Box::pin(async move { read(ctx, id).await }))
    }
}

/// Reads the next pieces of copy `id`, on the database's thread.
async fn read(ctx: &Ctx, id: u64) -> Result<Read, EngineError> {
    let began = Instant::now();
    let taken = ctx.copies.open.borrow_mut().remove(&id);
    let mut reader = taken.ok_or_else(|| storage_error("the copy was given up"))?;
    let mut pieces = Vec::new();
    let mut bytes = 0;
    loop {
        match reader.next(READ_SLICE).await {
            Ok(Some(piece)) => {
                bytes += piece.bytes();
                pieces.push(piece);
            }
            Ok(None) => break,
            Err(e) => {
                drop(reader);
                ctx.copies.close(id);
                return Err(txn_error(e));
            }
        }
        if bytes >= READ_BYTES || began.elapsed() >= READ_TIME {
            ctx.copies.put(id, reader);
            return Ok(Read {
                pieces,
                done: false,
            });
        }
    }
    drop(reader);
    ctx.copies.close(id);
    Ok(Read { pieces, done: true })
}

/// Copies the database of `worker`, packed, as it is now, into `target`,
/// an existing empty directory. Other jobs run on the database meanwhile;
/// what they change is not in the copy. The copy is written on this
/// thread. If it fails, delete what was written.
pub(crate) fn copy(
    worker: &Worker,
    fs: &PoolFs,
    target: &Path,
    config: DbConfig,
) -> Result<CompactStats, EngineError> {
    let copy = Copy::begin(worker)?;
    let stopped = |_| storage_error("the database was closed while it was copied");
    block_on(async {
        let mut writer = CopyWriter::create(fs, target, copy.database_id, copy.pages, config)
            .await
            .map_err(txn_error)?;
        let mut asked = Some(copy.ask()?);
        while let Some(answer) = asked.take() {
            let read = answer.recv().map_err(stopped)??;
            // The next pieces are read while these are written.
            if !read.done {
                asked = Some(copy.ask()?);
            }
            for piece in read.pieces {
                writer.add(piece).await.map_err(txn_error)?;
            }
        }
        writer.finish().await.map_err(txn_error)
    })
}

/// Runs `f` on the thread of `worker` at a moment when no copy of its
/// database is being read, waiting for the running ones to end first.
/// Other jobs run while it waits.
pub(crate) fn when_not_copied<T, F>(worker: &Worker, f: F) -> Result<T, EngineError>
where
    T: Send + 'static,
    F: for<'a> Fn(&'a Ctx) -> LocalFuture<'a, Result<T, EngineError>> + Send + Sync + 'static,
{
    let f = Arc::new(f);
    loop {
        let (tx, rx) = mpsc::sync_channel(1);
        let f = Arc::clone(&f);
        let ran = worker.call(move |ctx| {
            Box::pin(async move {
                if ctx.copies.is_empty() {
                    return f(ctx).await.map(Some);
                }
                ctx.copies.waiting.borrow_mut().push(tx);
                Ok(None)
            })
        })?;
        if let Some(v) = ran {
            return Ok(v);
        }
        // An error means the thread stopped, which the next call reports.
        let _ = rx.recv();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::sync::atomic::{AtomicBool, Ordering};

    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;

    use super::*;
    use crate::{Engine, StoreMode};

    /// While a copy is read, stores and reads go on; an index build and a
    /// compaction wait until it is done, without holding anyone up.
    #[test]
    fn only_builds_and_compactions_wait_for_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let access = AccessControl::in_memory(ScramCredential::new("a password", 4096).unwrap());
        let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
        let a = engine.session("admin");
        a.create_database("d").unwrap();
        a.create_collection("d", "c").unwrap();
        assert!(a.defer_value_index("d", "c").unwrap());
        let worker = engine.resources.worker("d").unwrap();

        let copy = Copy::begin(&worker).unwrap();
        let (built, compacted) = (AtomicBool::new(false), AtomicBool::new(false));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                engine
                    .session("admin")
                    .build_value_indexes("d", "c")
                    .unwrap();
                built.store(true, Ordering::Relaxed);
            });
            scope.spawn(|| {
                engine.session("admin").compact_database("d").unwrap();
                compacted.store(true, Ordering::Relaxed);
            });
            for n in 0..200 {
                let path = format!("c/{n}.xml");
                a.store_document("d", &path, StoreMode::Create, b"<a/>".to_vec())
                    .unwrap();
                a.retrieve_document("d", &path).unwrap();
            }
            std::thread::sleep(Duration::from_millis(100));
            assert!(!built.load(Ordering::Relaxed) && !compacted.load(Ordering::Relaxed));
            drop(copy);
        });
        assert_eq!(a.list("d", "c").unwrap().len(), 200);
    }

    /// A copy whose database closes ends with an error.
    #[test]
    fn a_copy_of_a_dropped_database_fails() {
        let dir = tempfile::tempdir().unwrap();
        let access = AccessControl::in_memory(ScramCredential::new("a password", 4096).unwrap());
        let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
        let a = engine.session("admin");
        a.create_database("d").unwrap();
        let worker = engine.resources.worker("d").unwrap();
        let copy = Copy::begin(&worker).unwrap();
        a.drop_database("d").unwrap();
        assert!(copy.ask().is_err());
        drop(copy);
        // The name is free, and nothing holds the old files.
        a.create_database("d").unwrap();
    }
}
