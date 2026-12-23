//! One thread per open database.
//!
//! A [`urdr_txn::Database`] is neither `Send` nor `Sync`: it lives on one
//! thread and is driven by futures. Each database therefore gets its own
//! thread that runs one job at a time to completion, and callers on other
//! threads hand it jobs and wait for the answer. Work that needs no
//! database, such as parsing a document to store, is done by the caller
//! before it hands the job over, so callers working in parallel keep the
//! thread busy with storing alone. Reading is split the same way: the
//! thread fetches a document's chunks as stored, a batch per job, and the
//! caller decodes them ([`crate::doc_reads`], decision
//! `caller-thread-decode`).
//!
//! Between jobs the thread collects the versions of changed records that
//! nobody needs any more, a piece at a time ([`crate::turns`]), and
//! checkpoints the database: after a job once
//! [`CHECKPOINT_LOG_BYTES`] were logged since the last checkpoint, and when
//! idle for [`CHECKPOINT_IDLE`] after any change. Idle for [`BUILD_IDLE`],
//! it also builds the value indexes a bulk import left deferred.
//!
//! A compaction (decision 77) also runs between jobs: the thread copies
//! its database into [`COMPACT_DIR`], closes it, and opens it again, which
//! swaps the copy in. It waits for the reads that are between two
//! batches, whose snapshots closing the database would end.

use std::cell::RefCell;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use urdr_catalog::Catalog;
use urdr_io::PoolFs;
use urdr_txn::{CompactStats, Database, DbConfig, SystemClock};

use crate::error::EngineError;
use crate::keys::XQueryKeys;
use crate::late::PinFor;
use crate::resources::storage_error;
use crate::turns::Cleaning;

/// A database thread checkpoints after a job once this much was logged
/// since the last checkpoint, which keeps crash recovery short. Not much
/// less: the first change to each page after a checkpoint logs the whole
/// page, so frequent checkpoints multiply the log (decision 62: every 64 MB
/// made a bulk load three times slower).
const CHECKPOINT_LOG_BYTES: u64 = 256 * 1024 * 1024;

/// How long a database thread that stops collects old versions at most.
/// What is left is collected after the next start.
const LAST_CLEANING: Duration = Duration::from_secs(5);

/// The stack of a database's thread: what the server gives the threads
/// that run queries. The thread evaluates the key expressions of range
/// indexes as it stores documents, and those are queries: evaluating one
/// recurses once for each level it nests, and a key whose function calls
/// itself could overflow the 2 MiB of a default thread, which aborts the
/// whole process. The thread says what it has, so the evaluator stops
/// such a key with an error. Only the pages a thread touches use memory.
const DATABASE_THREAD_STACK: usize = 16 << 20;

/// A database thread with nothing to do for this long checkpoints if
/// anything changed since the last checkpoint.
const CHECKPOINT_IDLE: Duration = Duration::from_secs(30);

/// A database thread with nothing to do for this long builds the value
/// indexes a bulk import deferred and did not build, such as one cut
/// short (decision `bulk-import`). Long enough that a pause between the
/// files of an import does not trigger it.
pub(crate) const BUILD_IDLE: Duration = Duration::from_secs(300);

/// The subdirectory of a database directory that a compaction copies into.
/// It is removed once the copy has been swapped in, and whatever an
/// interrupted copy left there is removed before the next one starts.
pub(crate) const COMPACT_DIR: &str = "compact";

/// What a job sees: the open database and its catalog.
pub(crate) struct Ctx {
    pub(crate) db: Database<PoolFs>,
    pub(crate) catalog: Catalog<PoolFs>,
    /// Collection listings kept between queries until the next commit.
    pub(crate) listings: RefCell<crate::available::Listings>,
    /// Transactions open between requests (U-05).
    pub(crate) txns: crate::txns::OpenTxns,
    /// Stored documents being read for streamed transformations (X-05).
    pub(crate) reads: crate::stored_stream::OpenReads,
    /// Reads of queries' documents that wait for their next batch
    /// (decision `caller-thread-decode`).
    pub(crate) doc_reads: crate::doc_reads::OpenDocReads,
    /// Snapshots pinned for queries that read documents late (decision
    /// `late-reads`).
    pub(crate) pins: crate::late::Pins,
    /// Copies of the database being read for backups (decision
    /// `copy-in-pieces`).
    pub(crate) copies: crate::copies::OpenCopies,
    /// How long the jobs of those copies may take.
    pub(crate) turns: crate::turns::Turns,
    /// Collects old versions between jobs.
    cleaning: Cleaning,
}

/// A future that runs on a database thread.
pub(crate) type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

type Job = Box<dyn for<'a> FnOnce(&'a Ctx) -> LocalFuture<'a, ()> + Send>;

/// What a database thread is asked to do.
enum Msg {
    /// Run a job.
    Job(Job),
    /// Compact the database and send back what it copied.
    Compact(mpsc::SyncSender<Result<CompactStats, EngineError>>),
}

/// How a database thread opens its database.
pub(crate) enum Open {
    /// Create a new database in an existing, empty directory.
    Create([u8; 16]),
    /// Open an existing database, recovering from a crash if needed.
    Existing,
}

/// A handle to a database thread. Dropping the last handle stops the
/// thread once its queued jobs are done.
#[derive(Debug)]
pub(crate) struct Worker {
    /// A number no other database opened in this process has had, so a
    /// database dropped and created again under the same name is told
    /// apart from the old one, whose document IDs it may reuse.
    pub(crate) incarnation: u64,
    dir: PathBuf,
    jobs: Mutex<Option<mpsc::Sender<Msg>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Worker {
    /// Starts a thread for the database in `dir` and waits until it is
    /// open.
    /// `cache_pages` is the most pages its buffer manager keeps in memory;
    /// `build_threads` the threads its index builds use, 0 for the default.
    pub(crate) fn start(
        fs: &PoolFs,
        dir: &Path,
        open: Open,
        cache_pages: usize,
        build_threads: usize,
    ) -> Result<Self, EngineError> {
        let (jobs_tx, jobs_rx) = mpsc::channel::<Msg>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), EngineError>>(1);
        let fs = fs.clone();
        let thread_dir = dir.to_path_buf();
        let thread = thread::Builder::new()
            .name(format!("urdr-db {}", dir.display()))
            .stack_size(DATABASE_THREAD_STACK)
            .spawn(move || {
                urdr_xq_exec::set_thread_stack(DATABASE_THREAD_STACK);
                let mut ctx = match block_on(open_database(
                    &fs,
                    &thread_dir,
                    open,
                    cache_pages,
                    build_threads,
                )) {
                    Ok(ctx) => {
                        let _ = ready_tx.send(Ok(()));
                        ctx
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let mut last_job = Instant::now();
                // Compactions asked for while queries' reads waited for
                // their next batches: they run once those reads are done.
                let mut waiting: Vec<mpsc::SyncSender<Result<CompactStats, EngineError>>> =
                    Vec::new();
                loop {
                    // Idle transactions are rolled back before waiting, not
                    // after a job arrived: a step that reached the thread
                    // in time runs, however long the job before it took.
                    block_on(crate::txns::expire(&ctx));
                    // A failed checkpoint is safe to skip: the log still
                    // holds every change, and the next one tries again.
                    // Wakes up in time to roll back an open transaction
                    // that was idle too long.
                    let wait = if ctx.cleaning.is_going() {
                        Duration::ZERO
                    } else {
                        ctx.txns
                            .next_timeout()
                            .map_or(CHECKPOINT_IDLE, |t| t.min(CHECKPOINT_IDLE))
                    };
                    let received = jobs_rx.recv_timeout(wait);
                    ctx.doc_reads.expire();
                    ctx.pins.expire();
                    let mut timed_out = false;
                    match received {
                        Ok(Msg::Job(job)) => {
                            let began = Instant::now();
                            block_on(job(&ctx));
                            // Large documents stored in batches get their
                            // full-text and range entries now; a failure
                            // leaves them waiting for the next job.
                            if ctx.txns.is_empty() {
                                let _ = block_on(ctx.catalog.index_pending());
                            }
                            if ctx.db.log_since_checkpoint() >= CHECKPOINT_LOG_BYTES {
                                let _ = block_on(ctx.db.write_checkpoint());
                            }
                            let took = began.elapsed();
                            ctx.turns.ran(took);
                            ctx.cleaning.ran(took);
                            // What fails is tried again after later changes.
                            let _ = block_on(ctx.cleaning.piece(&ctx.db));
                            // The transaction the job worked in is idle from now.
                            ctx.txns.touch_used();
                            last_job = Instant::now();
                        }
                        Ok(Msg::Compact(reply)) => match cannot_compact(&ctx) {
                            Some(e) => {
                                let _ = reply.send(Err(e));
                            }
                            None => waiting.push(reply),
                        },
                        Err(mpsc::RecvTimeoutError::Timeout) if ctx.cleaning.is_going() => {
                            let _ = block_on(ctx.cleaning.piece(&ctx.db));
                            // Collecting much logs much.
                            if ctx.db.log_since_checkpoint() >= CHECKPOINT_LOG_BYTES {
                                let _ = block_on(ctx.db.write_checkpoint());
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => timed_out = true,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    // A compaction closes the database, which would end
                    // the snapshots of the reads waiting for batches: it
                    // waits for them, and new reads meanwhile leave none
                    // open (decision `caller-thread-decode`). So it does
                    // for queries that read their collections as they come
                    // to them (decision `collection-pieces`), and for
                    // backups (decision `copy-in-pieces`). Those can take
                    // minutes, so reads go on in batches beside them.
                    let copied = !ctx.copies.is_empty();
                    ctx.doc_reads.hold(!waiting.is_empty() && !copied);
                    if !waiting.is_empty()
                        && !copied
                        && ctx.doc_reads.is_empty()
                        && ctx.pins.none_for(PinFor::Pieces)
                        && ctx.pins.none_for(PinFor::Results)
                    {
                        ctx.doc_reads.hold(false);
                        let mut replies = std::mem::take(&mut waiting).into_iter();
                        let Some(reply) = replies.next() else {
                            continue;
                        };
                        // A transaction or a streamed read may have begun
                        // while the compaction waited.
                        let result = if let Some(e) = cannot_compact(&ctx) {
                            Err(e)
                        } else {
                            let (reopened, result) = block_on(compact(
                                &fs,
                                &thread_dir,
                                ctx,
                                cache_pages,
                                build_threads,
                            ));
                            match reopened {
                                Some(c) => ctx = c,
                                // The database could not be opened again;
                                // queued jobs fail as if the thread stopped,
                                // and the next start tries again.
                                None => {
                                    let _ = reply.send(result);
                                    return;
                                }
                            }
                            result
                        };
                        // Several asked while the reads finished: the one
                        // compaction answers them all.
                        for other in replies {
                            let _ = other.send(result.clone());
                        }
                        let _ = reply.send(result);
                        continue;
                    }
                    // The idle work waits until the thread was idle for
                    // the whole of CHECKPOINT_IDLE.
                    if timed_out && last_job.elapsed() >= CHECKPOINT_IDLE {
                        // Nothing deferred costs one read of an empty
                        // tree; a failed build leaves the indexes
                        // deferred for the next try or open.
                        if last_job.elapsed() >= BUILD_IDLE {
                            let _ = block_on(ctx.catalog.build_value_indexes());
                        }
                        if ctx.db.log_since_checkpoint() > 0 {
                            let _ = block_on(ctx.db.write_checkpoint());
                            // Whatever snapshots were dropped since.
                            ctx.cleaning.look();
                        }
                    }
                }
                // A checkpoint shortens recovery at the next start; the log
                // makes it safe to skip if it fails.
                let until = Instant::now() + LAST_CLEANING;
                let _ = block_on(ctx.db.collect_garbage_until(|_| Instant::now() >= until));
                let _ = block_on(ctx.db.write_checkpoint());
            })
            .map_err(|e| storage_error(format!("cannot start a database thread: {e}")))?;
        let opened = ready_rx
            .recv()
            .unwrap_or_else(|_| Err(storage_error("the database thread stopped")));
        if let Err(e) = opened {
            let _ = thread.join();
            return Err(e);
        }
        static OPENED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Ok(Self {
            incarnation: OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            dir: dir.to_path_buf(),
            jobs: Mutex::new(Some(jobs_tx)),
            thread: Mutex::new(Some(thread)),
        })
    }

    /// The database directory.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Runs `f` on the database thread and waits for its result.
    pub(crate) fn call<T, F>(&self, f: F) -> Result<T, EngineError>
    where
        T: Send + 'static,
        F: for<'a> FnOnce(&'a Ctx) -> LocalFuture<'a, Result<T, EngineError>> + Send + 'static,
    {
        self.ask(f)?
            .recv()
            .unwrap_or_else(|_| Err(storage_error("the database thread stopped")))
    }

    /// Hands `f` to the database thread, like [`call`](Self::call), but
    /// does not wait: the result comes through the channel, which closes
    /// without one if the thread stops first.
    pub(crate) fn ask<T, F>(
        &self,
        f: F,
    ) -> Result<mpsc::Receiver<Result<T, EngineError>>, EngineError>
    where
        T: Send + 'static,
        F: for<'a> FnOnce(&'a Ctx) -> LocalFuture<'a, Result<T, EngineError>> + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |ctx| {
            Box::pin(async move {
                let _ = tx.send(f(ctx).await);
            })
        });
        self.send(Msg::Job(job))?;
        Ok(rx)
    }

    /// Compacts the database between jobs and waits until the copy is
    /// swapped in (decision 77). Jobs queued meanwhile run afterwards, on
    /// the compacted database.
    pub(crate) fn compact(&self) -> Result<CompactStats, EngineError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Msg::Compact(tx))?;
        rx.recv()
            .unwrap_or_else(|_| Err(storage_error("the database thread stopped")))
    }

    fn send(&self, msg: Msg) -> Result<(), EngineError> {
        let sender = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| storage_error("the database is closed"))?;
        sender
            .send(msg)
            .map_err(|_| storage_error("the database thread stopped"))
    }

    /// Stops the thread after its queued jobs and waits for it, so the
    /// database's files are closed when this returns.
    pub(crate) fn stop(&self) {
        drop(self.jobs.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Why the database cannot be compacted now, if it cannot: compacting
/// closes it, which would roll the open transactions back and end the
/// snapshots of streamed reads and of queries that read documents late.
fn cannot_compact(ctx: &Ctx) -> Option<EngineError> {
    if !ctx.txns.is_empty() {
        Some(storage_error(
            "the database cannot be compacted while a transaction is open",
        ))
    } else if !ctx.reads.is_empty() {
        Some(storage_error(
            "the database cannot be compacted while a streamed transformation reads it",
        ))
    } else if !ctx.pins.none_for(PinFor::Late) {
        Some(storage_error(
            "the database cannot be compacted while a query that reads documents late runs",
        ))
    } else {
        None
    }
}

/// The settings a database is opened with: the buffer manager keeps at
/// most `cache_pages` pages in memory.
pub(crate) fn db_config(cache_pages: usize) -> DbConfig {
    let mut config = DbConfig::default();
    config.buffer.capacity = cache_pages;
    config
}

async fn open_database(
    fs: &PoolFs,
    dir: &Path,
    open: Open,
    cache_pages: usize,
    build_threads: usize,
) -> Result<Ctx, EngineError> {
    let config = db_config(cache_pages);
    let creating = matches!(open, Open::Create(_));
    let db = match open {
        Open::Create(id) => Database::create(fs, dir, id, config).await,
        Open::Existing => Database::open(fs, dir, config).await,
    }
    .map_err(|e| storage_error(format!("database in {}: {e}", dir.display())))?;
    // Opening finished any swap, so what is left of a copy is not needed.
    remove_copy(dir)?;
    // Before the catalog, which would read records of another format
    // (decision `format-upgrade`).
    if creating {
        crate::format::record_version(&db, dir, crate::DATA_FORMAT_VERSION).await?;
    } else {
        let version = crate::format::version_of(&db, dir).await?;
        crate::format::check(version, crate::DATA_FORMAT_VERSION, dir)?;
    }
    let catalog = Catalog::open_with_threads(&db, Rc::new(SystemClock), build_threads)
        .await
        .map_err(|e| storage_error(format!("catalog in {}: {e}", dir.display())))?;
    // Key expressions of declared indexes are XQuery (decision 51).
    catalog.set_key_evaluator(Rc::new(XQueryKeys::default()));
    Ok(Ctx {
        db,
        catalog,
        listings: RefCell::default(),
        txns: crate::txns::OpenTxns::default(),
        reads: crate::stored_stream::OpenReads::default(),
        doc_reads: crate::doc_reads::OpenDocReads::default(),
        pins: crate::late::Pins::default(),
        copies: crate::copies::OpenCopies::default(),
        turns: crate::turns::Turns::default(),
        cleaning: Cleaning::new(),
    })
}

/// Removes the compaction directory of `dir` with whatever is in it.
pub(crate) fn remove_copy(dir: &Path) -> Result<(), EngineError> {
    let target = dir.join(COMPACT_DIR);
    match std::fs::remove_dir_all(&target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(storage_error(format!("{}: {e}", target.display()))),
    }
}

/// Most pages the copy that a compaction writes keeps in memory: as many
/// as a backup's copy keeps, the buffer manager's default (128 MiB). The
/// copy fills each page once, in key order, and never reads it again, so
/// a small cache is enough; with the database's own cache it would hold
/// two full caches at once.
pub(crate) fn copy_pages(cache_pages: usize) -> usize {
    cache_pages.min(DbConfig::default().buffer.capacity)
}

/// Copies the database into [`COMPACT_DIR`], closes it and opens it
/// again, which swaps the copy in. Returns the database to go on with,
/// or `None` if it could not be opened again, and the outcome.
async fn compact(
    fs: &PoolFs,
    dir: &Path,
    ctx: Ctx,
    cache_pages: usize,
    build_threads: usize,
) -> (Option<Ctx>, Result<CompactStats, EngineError>) {
    let target = dir.join(COMPACT_DIR);
    let prepared = remove_copy(dir).and_then(|()| {
        std::fs::create_dir(&target)
            .map_err(|e| storage_error(format!("{}: {e}", target.display())))
    });
    if let Err(e) = prepared {
        return (Some(ctx), Err(e));
    }
    let copied = ctx
        .db
        .compact_into(fs, &target, db_config(copy_pages(cache_pages)))
        .await
        .map_err(|e| storage_error(format!("compacting {}: {e}", dir.display())));
    let stats = match copied {
        Ok(stats) => stats,
        // The database stays as it was and takes transactions again.
        Err(e) => {
            let _ = remove_copy(dir);
            return (Some(ctx), Err(e));
        }
    };
    // Every file must be closed before the copy's files replace them.
    drop(ctx);
    match open_database(fs, dir, Open::Existing, cache_pages, build_threads).await {
        Ok(ctx) => (Some(ctx), Ok(stats)),
        Err(e) => (None, Err(e)),
    }
}

/// Wakes a parked thread.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs a future to completion on this thread. The I/O pool wakes the
/// thread when a read or write finishes.
pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compaction_copy_keeps_no_more_pages_than_a_backup_copy() {
        let backup = DbConfig::default().buffer.capacity;
        assert_eq!(copy_pages(backup * 8), backup);
        assert_eq!(copy_pages(backup), backup);
        // A database told to keep fewer pages keeps its copy as small.
        assert_eq!(copy_pages(64), 64);
    }
}
