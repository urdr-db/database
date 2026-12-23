//! Copying a database while it goes on (decision `copy-in-pieces`).
//!
//! A backup used to be one job on the database's thread, so every other
//! request waited until the whole copy was written: about a minute for a
//! gigabyte of XML. Now the thread only reads the records, for a few
//! milliseconds in one job ([`crate::turns`]), and the thread that asked
//! for the backup writes them into the copy. Other callers' jobs run
//! between two reads.
//!
//! The database's thread keeps the reader ([`OpenCopies`]), whose snapshot
//! makes every piece show the same moment. While one is open no index is
//! rebuilt ([`when_not_copied`]) and no compaction takes the place of the
//! database, because both would take the records away from under the
//! snapshot. A compaction copies the same way ([`crate::compact`]), and
//! follows what changes meanwhile ([`Copy::changes`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use urdr_io::PoolFs;
use urdr_txn::{CompactStats, CopyChanges, CopyPiece, CopyReader, CopyWriter, DbConfig};

use crate::disk_reserve::CopyWatch;
use crate::error::EngineError;
use crate::resources::{storage_error, txn_error};
use crate::worker::{Ctx, LocalFuture, Worker, block_on};

/// Bytes of records read between two looks at the clock.
const READ_SLICE: usize = 64 * 1024;

/// Bytes of records one job reads at most: the copy's thread holds what
/// two jobs read.
const READ_BYTES: usize = 16 * 1024 * 1024;

/// Changes read between two looks at the clock: at first, and at most. More
/// at a time are read faster, as many are in the same places.
const CHANGES_SLICE: usize = 64;
const MOST_CHANGES_SLICE: usize = 4096;

/// A copy just begun: its number, the database's ID and its pages.
type Begun = (u64, [u8; 16], u64);

/// A pause after a change takes at most so many times what the change took.
const MOST_SLOW: u32 = 4;

/// The longest pause after a change.
const LONGEST_PAUSE: Duration = Duration::from_millis(500);

/// The copies being read on a database's thread.
#[derive(Default)]
pub(crate) struct OpenCopies {
    open: RefCell<HashMap<u64, CopyReader<PoolFs>>>,
    /// Callers waiting until no copy is being read.
    waiting: RefCell<Vec<mpsc::SyncSender<()>>>,
    /// How much changes are slowed down
    /// ([`slow_changes`](Self::slow_changes)).
    slow: Cell<u32>,
}

impl OpenCopies {
    /// Keeps `reader` as a new copy.
    fn add(&self, reader: CopyReader<PoolFs>) -> Begun {
        // No number comes twice, not even after the database was closed and
        // opened again: a copy that ends late must not end another one.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let begun = (id, reader.database_id(), reader.pages());
        self.put(id, reader);
        begun
    }

    /// Whether no copy is being read.
    pub(crate) fn is_empty(&self) -> bool {
        self.open.borrow().is_empty()
    }

    pub(crate) fn put(&self, id: u64, reader: CopyReader<PoolFs>) {
        self.open.borrow_mut().insert(id, reader);
    }

    /// The reader of copy `id`, taken out. Put it back or close the copy.
    pub(crate) fn take(&self, id: u64) -> Result<CopyReader<PoolFs>, EngineError> {
        let taken = self.open.borrow_mut().remove(&id);
        taken.ok_or_else(|| storage_error("the copy was given up"))
    }

    /// How many changes copy `id` has not read yet.
    pub(crate) fn changes_left(&self, id: u64) -> usize {
        let open = self.open.borrow();
        open.get(&id).map_or(0, CopyReader::changes_left)
    }

    /// How many changes the copies have not read yet, in all.
    pub(crate) fn all_changes_left(&self) -> usize {
        let open = self.open.borrow();
        open.values().map(CopyReader::changes_left).sum()
    }

    /// Lets the database's thread pause after each job that changes
    /// something, until no copy is being read: as long as the job took, and
    /// longer each time this is called. A compaction asks for it when the
    /// changes come faster than it can put them into its copy.
    pub(crate) fn slow_changes(&self) {
        self.slow.set((self.slow.get() + 1).min(MOST_SLOW));
    }

    /// How long to pause after a job that took `time` and changed
    /// something.
    pub(crate) fn pause_after(&self, time: Duration) -> Duration {
        time.saturating_mul(self.slow.get()).min(LONGEST_PAUSE)
    }

    /// How many copies are being read.
    pub(crate) fn len(&self) -> usize {
        self.open.borrow().len()
    }

    /// Ends copy `id`, if it is still being read.
    pub(crate) fn close(&self, id: u64) {
        drop(self.open.borrow_mut().remove(&id));
        if self.is_empty() {
            self.slow.set(0);
            for w in self.waiting.borrow_mut().drain(..) {
                let _ = w.send(());
            }
        }
    }
}

/// What one job read of a copy.
struct Read {
    pieces: Vec<CopyPiece>,
    /// Whether that was all. A backup's reader is closed then; a
    /// compaction's goes on to read what changed.
    done: bool,
}

/// What one job read of the changes made since a copy began.
pub(crate) struct ReadChanges {
    pub(crate) changes: CopyChanges,
    /// Changes not read yet.
    pub(crate) left: usize,
}

/// A copy being read. Dropping it lets go of the reader.
pub(crate) struct Copy<'a> {
    worker: &'a Worker,
    pub(crate) id: u64,
    database_id: [u8; 16],
    pages: u64,
    /// Whether it is for a compaction, which follows the changes.
    follows: bool,
}

impl Drop for Copy<'_> {
    fn drop(&mut self) {
        let (id, follows) = (self.id, self.follows);
        // Nobody waits for it: the thread may be busy, or stopped.
        let _ = self.worker.ask(move |ctx| {
            Box::pin(async move {
                ctx.copies.close(id);
                if follows {
                    ctx.doc_reads.hold(false);
                }
                Ok(())
            })
        });
    }
}

impl<'a> Copy<'a> {
    fn begin(worker: &'a Worker) -> Result<Self, EngineError> {
        let begun = worker.call(|ctx| {
            Box::pin(async move {
                let reader = ctx.db.begin_copy().await.map_err(txn_error)?;
                Ok(ctx.copies.add(reader))
            })
        })?;
        Ok(Self::of(worker, begun, false))
    }

    /// Begins a copy for a compaction, once no other copy is being read.
    pub(crate) fn begin_compaction(worker: &'a Worker) -> Result<Self, EngineError> {
        let begun = when_not_copied(worker, |ctx| {
            Box::pin(async move {
                let reader = ctx.db.begin_compaction().await.map_err(txn_error)?;
                Ok(ctx.copies.add(reader))
            })
        })?;
        Ok(Self::of(worker, begun, true))
    }

    fn of(worker: &'a Worker, (id, database_id, pages): Begun, follows: bool) -> Self {
        Self {
            worker,
            id,
            database_id,
            pages,
            follows,
        }
    }

    /// Reads everything and writes it into `target`, an existing empty
    /// directory, on this thread. Stops when `watch` says that the disk
    /// gets too full.
    pub(crate) async fn write(
        &self,
        fs: &PoolFs,
        target: &Path,
        config: DbConfig,
        watch: &mut CopyWatch,
    ) -> Result<CopyWriter<PoolFs>, EngineError> {
        let mut writer = CopyWriter::create(fs, target, self.database_id, self.pages, config)
            .await
            .map_err(txn_error)?;
        let mut asked = Some(self.ask()?);
        while let Some(answer) = asked.take() {
            let read = answer
                .recv()
                .map_err(|_| storage_error("the database was closed while it was copied"))??;
            // The next pieces are read while these are written.
            if !read.done {
                asked = Some(self.ask()?);
            }
            for piece in read.pieces {
                watch.copying(piece.bytes()).map_err(txn_error)?;
                writer.add(piece).await.map_err(txn_error)?;
            }
        }
        Ok(writer)
    }

    /// Reads changes made since the copy began, in one job.
    pub(crate) fn changes(&self) -> Result<ReadChanges, EngineError> {
        self.worker.check_goes_on()?;
        let id = self.id;
        self.worker
            .call(move |ctx| Box::pin(async move { read_changes(ctx, id).await }))
    }

    /// Asks for the next pieces.
    fn ask(&self) -> Result<mpsc::Receiver<Result<Read, EngineError>>, EngineError> {
        self.worker.check_goes_on()?;
        let (id, follows) = (self.id, self.follows);
        self.worker
            .ask(move |ctx| Box::pin(async move { read(ctx, id, follows).await }))
    }
}

/// Reads the next pieces of copy `id`, on the database's thread. The
/// reader stays open after the last ones if `follows`.
async fn read(ctx: &Ctx, id: u64, follows: bool) -> Result<Read, EngineError> {
    let turn = ctx.turns.begin();
    let mut reader = ctx.copies.take(id)?;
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
        if bytes >= READ_BYTES || turn.is_over() {
            ctx.copies.put(id, reader);
            return Ok(Read {
                pieces,
                done: false,
            });
        }
    }
    ctx.copies.put(id, reader);
    if !follows {
        ctx.copies.close(id);
    }
    Ok(Read { pieces, done: true })
}

/// Reads changes for copy `id`, on the database's thread.
async fn read_changes(ctx: &Ctx, id: u64) -> Result<ReadChanges, EngineError> {
    // While changes are slowed down, reading them takes longer pieces.
    let turn = ctx.turns.begin_longer(ctx.copies.slow.get());
    let mut reader = ctx.copies.take(id)?;
    let mut changes = CopyChanges::default();
    let mut slice = CHANGES_SLICE;
    loop {
        let before = reader.changes_left();
        match reader.changes(slice).await {
            Ok(later) => changes.add(later),
            Err(e) => {
                drop(reader);
                ctx.copies.close(id);
                return Err(txn_error(e));
            }
        }
        let left = reader.changes_left();
        if left == 0 || left == before || turn.is_over() {
            ctx.copies.put(id, reader);
            return Ok(ReadChanges { changes, left });
        }
        slice = (slice * 2).min(MOST_CHANGES_SLICE);
    }
}

/// Copies the database of `worker`, packed, as it is now, into `target`,
/// an existing empty directory. Other jobs run on the database meanwhile;
/// what they change is not in the copy. The copy is written on this
/// thread, and stops when less than `keep` bytes of the disk are free. If
/// it fails, delete what was written.
pub(crate) fn copy(
    worker: &Worker,
    fs: &PoolFs,
    target: &Path,
    config: DbConfig,
    keep: u64,
) -> Result<CompactStats, EngineError> {
    let mut watch = CopyWatch::new(target, keep);
    let copy = Copy::begin(worker)?;
    block_on(async {
        let writer = copy.write(fs, target, config, &mut watch).await?;
        let copied = writer.finish().await.map_err(txn_error)?;
        Ok(copied.stats)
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
    use std::sync::atomic::AtomicBool;

    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;

    use super::*;
    use crate::{Engine, StoreMode};

    /// Changes wait longer each time a compaction cannot follow them, up to
    /// a limit, and no more once no copy is being read.
    #[test]
    fn changes_are_slowed_down_step_by_step() {
        let copies = OpenCopies::default();
        let took = Duration::from_millis(100);
        assert_eq!(copies.pause_after(took), Duration::ZERO);
        for times in [1, 2, 3, 4, 4] {
            copies.slow_changes();
            assert_eq!(copies.pause_after(took), took * times);
        }
        assert_eq!(copies.pause_after(took * 9), LONGEST_PAUSE);
        copies.close(0);
        assert_eq!(copies.pause_after(took), Duration::ZERO);
    }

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
            std::thread::sleep(std::time::Duration::from_millis(100));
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
