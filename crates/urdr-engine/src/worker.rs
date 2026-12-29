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
//! nobody needs any more, a piece at a time ([`crate::turns`]). It begins a
//! checkpoint after a job once enough was logged since the last one, and
//! when idle for [`CHECKPOINT_IDLE`] after any change; that goes on beside
//! the jobs ([`crate::checkpoints`]). Idle for [`BUILD_IDLE`], it also
//! builds the value indexes a bulk import left deferred.
//!
//! A compaction (decision 77) copies the database into [`COMPACT_DIR`]
//! while jobs go on ([`crate::compact`], decision `online-compaction`). At
//! the end the thread puts the copy in place ([`Switch`]): between two
//! jobs it reads the last changes for the copy, closes the database and
//! opens it again, which swaps the copy in. It does so at a moment when
//! nobody is in the middle of something that closing the database would
//! end, such as an open transaction or a read between two batches.
//!
//! When the log could not be flushed, or the thread ended, the worker says
//! so ([`Worker::failure`]), and [`crate::reopen`] opens the database again
//! once that can help. Reads go on until then.

use std::cell::RefCell;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use urdr_catalog::Catalog;
use urdr_io::PoolFs;
use urdr_txn::{
    CompactStats, CopyChanges, CopyFiles, Database, DbConfig, LogFailure, SystemClock, TxnError,
};

use crate::checkpoints::{self, Checkpoints};
use crate::disk_reserve::{DiskReserve, free_space};
use crate::error::EngineError;
use crate::keys::XQueryKeys;
use crate::late::PinFor;
use crate::resources::{catalog_error, storage_error};
use crate::turns::Cleaning;

/// The least log worth a checkpoint, however full the disk is.
const CHECKPOINT_FROM: u64 = 16 * 1024 * 1024;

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

/// Free disk space a database that ran out of it needs before it is
/// opened again, beside room for the log that is replayed then: two new
/// log segments and some for the pages that change.
const REOPEN_SPACE: u64 = 64 << 20;

/// Why a database takes no more writes until it is opened again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// Its disk is full. It can be opened again with this many bytes free.
    DiskFull {
        /// Bytes that must be free.
        needs: u64,
    },
    /// Its disk failed a write. What reached the disk is not known, so
    /// opening it again is left to the administrator.
    Disk,
    /// Its thread ended: a job panicked, or the database could not be
    /// opened after a compaction.
    Stopped,
}

/// Sets [`Failure::Stopped`] when its thread ends, however that happens.
struct Ended(Arc<OnceLock<Failure>>);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.set(Failure::Stopped);
    }
}

/// The thread's own work between jobs. Nobody waits for its result, so a
/// failure goes to the log: once, until the same work succeeds again.
struct Background<'a> {
    dir: &'a Path,
    failing: std::collections::BTreeSet<&'static str>,
}

impl Background<'_> {
    fn note<T, E: std::fmt::Display>(&mut self, what: &'static str, result: Result<T, E>) {
        let database = self.dir.display();
        match result {
            Ok(_) => {
                if self.failing.remove(what) {
                    tracing::info!("database in {database}: {what} works again");
                }
            }
            Err(e) => {
                if self.failing.insert(what) {
                    tracing::warn!(
                        "database in {database}: {what} failed and will be tried again: {e}"
                    );
                }
            }
        }
    }
}

/// Records and logs a failure of the database's log, once. Returns whether
/// it has failed.
fn log_failed(ctx: &Ctx, dir: &Path, failure: &OnceLock<Failure>) -> bool {
    let Some(cause) = ctx.db.log_failure() else {
        return false;
    };
    let needs = ctx.db.log_since_checkpoint().saturating_add(REOPEN_SPACE);
    let why = match cause {
        LogFailure::DiskFull => Failure::DiskFull { needs },
        LogFailure::Disk(_) => Failure::Disk,
    };
    if failure.set(why).is_ok() {
        let database = dir.display();
        match cause {
            LogFailure::DiskFull => tracing::error!(
                "database in {database}: the disk is full. Writes are refused, reads go on. \
                 It takes writes again by itself once {} MB are free",
                needs.div_ceil(1_000_000)
            ),
            LogFailure::Disk(kind) => tracing::error!(
                "database in {database}: a write to the disk failed ({kind}). Writes are \
                 refused, reads go on. Check the disk, then restart the server"
            ),
        }
    }
    true
}

/// How much is logged before a checkpoint begins:
/// [`checkpoints::LOG_BYTES`], but less on a disk that is getting full.
/// Until the checkpoint the logged changes are still to be written to the
/// data file, so what the disk has free then would be less than it seems.
fn checkpoint_after(ctx: &Ctx, disk: &DiskReserve, dir: &Path) -> u64 {
    if ctx.db.log_since_checkpoint() < CHECKPOINT_FROM || disk.bytes() == 0 {
        return checkpoints::LOG_BYTES;
    }
    free_space(dir).map_or(checkpoints::LOG_BYTES, |free| {
        (free / 8).clamp(CHECKPOINT_FROM, checkpoints::LOG_BYTES)
    })
}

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
    /// `copy-in-pieces`) and compactions.
    pub(crate) copies: crate::copies::OpenCopies,
    /// Checks of the indexes being read (decision `index-check`).
    pub(crate) checks: crate::check::OpenChecks,
    /// How long the jobs of copies and checks may take.
    pub(crate) turns: crate::turns::Turns,
    /// Collects old versions between jobs.
    cleaning: Cleaning,
    /// Writes checkpoints beside jobs.
    checkpoints: Checkpoints,
}

/// A future that runs on a database thread.
pub(crate) type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

type Job = Box<dyn for<'a> FnOnce(&'a Ctx) -> LocalFuture<'a, ()> + Send>;

/// What a database thread is asked to do.
enum Msg {
    /// Run a job.
    Job(Job),
    /// Put a compaction's copy in place of the database.
    Switch(Switch),
}

/// The end of a compaction: its thread has written the copy, and asks the
/// database's thread to put it in place.
pub(crate) struct Switch {
    /// The copy's number among [`Ctx::copies`].
    pub(crate) copy: u64,
    /// How long to wait for a quiet moment.
    pub(crate) until: Instant,
    /// Do not wait on once more changes than this are missing in the copy.
    pub(crate) most_changes: usize,
    /// If more are missing, slow changes down
    /// ([`slow_changes`](crate::copies::OpenCopies::slow_changes)).
    pub(crate) slow_changes: bool,
    /// Whether reads fetch in one job each while it waits, so that sooner
    /// or later none is left between two batches.
    pub(crate) hold: bool,
    /// The last changes go here. The database takes no jobs from then
    /// until the copy is in place.
    pub(crate) changes: mpsc::SyncSender<CopyChanges>,
    /// The finished copy comes from here; the channel closes if it could
    /// not be finished.
    pub(crate) copied: mpsc::Receiver<CopyFiles>,
    /// The outcome.
    pub(crate) outcome: mpsc::SyncSender<Switched>,
}

/// The files that a compaction's copy replaced, kept open. The system
/// frees a file's space when nobody has it open any more. For a few
/// gigabytes that takes about a second, in which other reads and writes of
/// the disk wait too, so the compaction's thread frees them a piece at a
/// time ([`free`](Self::free)), not the database's.
#[derive(Debug)]
pub(crate) struct OldFiles {
    open: Vec<std::fs::File>,
}

impl OldFiles {
    /// Keeps the files in `dir` open: none where a file cannot be replaced
    /// while it is open, and none that cannot be opened. Those are freed at
    /// once.
    fn keep(dir: &Path) -> Self {
        let mut open = Vec::new();
        if cfg!(unix)
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            for path in entries.flatten().map(|e| e.path()) {
                if path.is_file() {
                    open.extend(std::fs::File::options().write(true).open(path));
                }
            }
        }
        Self { open }
    }

    /// Frees the space of those files that have no name any more, which
    /// nobody can open again, a piece at a time.
    pub(crate) fn free(self) {
        #[cfg(unix)]
        for file in &self.open {
            use std::os::unix::fs::MetadataExt;
            const PIECE: u64 = 16 << 20;
            let Ok(about) = file.metadata() else {
                continue;
            };
            if about.nlink() != 0 {
                continue;
            }
            let mut len = about.len();
            while len > 0 {
                len = len.saturating_sub(PIECE);
                // What fails here is freed when the file is closed.
                if file.set_len(len).and_then(|()| file.sync_all()).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
        drop(self.open);
    }
}

/// What came of a [`Switch`].
pub(crate) enum Switched {
    /// The copy is the database now. [`OldFiles::free`] what comes with it,
    /// on a thread that nobody waits for.
    Done(OldFiles),
    /// There was no quiet moment, for this reason; ask again.
    NotYet(EngineError),
    /// More changes are missing in the copy than [`Switch::most_changes`].
    TooMany,
    /// The compaction is over without a switch. The database goes on as it
    /// was, unless the error says that it could not be opened again.
    Failed(EngineError),
}

/// How a database thread opens its database.
pub(crate) enum Open {
    /// Create a new database in an existing, empty directory.
    Create([u8; 16]),
    /// Open an existing database, recovering from a crash if needed.
    Existing,
    /// Open a database again after a compaction, which jobs wait for: a
    /// value index left deferred stays so until the thread is idle.
    Again,
}

/// A handle to a database thread. Dropping the last handle stops the
/// thread once its queued jobs are done.
#[derive(Debug)]
pub(crate) struct Worker {
    /// A number no other database opened in this process has had, so a
    /// database dropped and created again under the same name is told
    /// apart from the old one, whose document IDs it may reuse.
    pub(crate) incarnation: u64,
    /// Held by the compaction that runs. When the last one that succeeded
    /// began, and what it did.
    pub(crate) compacting: Mutex<Option<(Instant, CompactStats)>>,
    /// Set when backups and compactions are to end.
    ending: AtomicBool,
    dir: PathBuf,
    jobs: Mutex<Option<mpsc::Sender<Msg>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Wakes the thread, which may wait for the disk and not for jobs.
    wake: Thread,
    failure: Arc<OnceLock<Failure>>,
    /// How much of the disk stays free.
    disk: Arc<DiskReserve>,
}

impl Worker {
    /// Why the database takes no more writes, or `None` while it does.
    /// Reading a database whose disk failed still works, unless it is
    /// [`Failure::Stopped`].
    pub(crate) fn failure(&self) -> Option<Failure> {
        self.failure.get().copied()
    }

    /// Marks the database as failed, which a test cannot make a real disk
    /// do.
    #[cfg(test)]
    pub(crate) fn fail(&self, failure: Failure) {
        assert!(self.failure.set(failure).is_ok(), "failed already");
    }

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
        disk: &Arc<DiskReserve>,
    ) -> Result<Self, EngineError> {
        let of_worker = Arc::clone(disk);
        let disk = Arc::clone(disk);
        let (jobs_tx, jobs_rx) = mpsc::channel::<Msg>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), EngineError>>(1);
        let fs = fs.clone();
        let thread_dir = dir.to_path_buf();
        let failure = Arc::new(OnceLock::new());
        let failed = Arc::clone(&failure);
        let thread = thread::Builder::new()
            .name(format!("urdr-db {}", dir.display()))
            .stack_size(DATABASE_THREAD_STACK)
            .spawn(move || {
                // Dropped last, when the database's files are closed.
                let ended = Ended(failed);
                let failed = &ended.0;
                let mut background = Background {
                    dir: &thread_dir,
                    failing: std::collections::BTreeSet::new(),
                };
                urdr_xq_exec::set_thread_stack(DATABASE_THREAD_STACK);
                let mut ctx = match block_on(open_database(
                    &fs,
                    &thread_dir,
                    open,
                    cache_pages,
                    build_threads,
                    &disk,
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
                // A compaction's switch waiting for a quiet moment.
                let mut switching: Option<Switch> = None;
                loop {
                    // Idle transactions are rolled back before waiting, not
                    // after a job arrived: a step that reached the thread
                    // in time runs, however long the job before it took.
                    block_on(crate::txns::expire(&ctx));
                    // A failed checkpoint is safe to skip: the log still
                    // holds every change, and the next one tries again.
                    // Wakes up in time to roll back an open transaction
                    // that was idle too long.
                    let mut wait = if ctx.cleaning.is_going() || ctx.checkpoints.is_going() {
                        Duration::ZERO
                    } else {
                        ctx.txns
                            .next_timeout()
                            .map_or(CHECKPOINT_IDLE, |t| t.min(CHECKPOINT_IDLE))
                    };
                    if let Some(s) = &switching {
                        wait = wait.min(s.until.saturating_duration_since(Instant::now()));
                    }
                    if let Some(ended) = ctx.checkpoints.ended() {
                        background.note("a checkpoint", ended);
                    }
                    let received = jobs_rx.recv_timeout(wait);
                    ctx.doc_reads.expire();
                    ctx.pins.expire();
                    let mut timed_out = false;
                    match received {
                        Ok(Msg::Job(job)) => {
                            let began = Instant::now();
                            let missing = ctx.copies.all_changes_left();
                            block_on(ctx.checkpoints.beside(job(&ctx)));
                            // Large documents stored in batches get their
                            // full-text and range entries now; a failure
                            // leaves them waiting for the next job.
                            if !log_failed(&ctx, &thread_dir, failed) && ctx.txns.is_empty() {
                                let pending = ctx.catalog.index_pending();
                                background.note(
                                    "indexing stored documents",
                                    block_on(ctx.checkpoints.beside(pending)),
                                );
                            }
                            let took = began.elapsed();
                            ctx.turns.ran(took);
                            ctx.cleaning.ran(took);
                            ctx.checkpoints.ran(took);
                            // What fails is tried again after later changes.
                            if !log_failed(&ctx, &thread_dir, failed) {
                                let piece = ctx.cleaning.piece(&ctx.db);
                                background.note(
                                    "collecting old versions",
                                    block_on(ctx.checkpoints.beside(piece)),
                                );
                                let due = checkpoint_after(&ctx, &disk, &thread_dir);
                                block_on(ctx.checkpoints.after_job(&ctx.db, due));
                            }
                            if ctx.copies.all_changes_left() > missing {
                                thread::sleep(ctx.copies.pause_after(took));
                            }
                            // The transaction the job worked in is idle from now.
                            ctx.txns.touch_used();
                            last_job = Instant::now();
                        }
                        Ok(Msg::Switch(s)) => switching = Some(s),
                        Err(mpsc::RecvTimeoutError::Timeout) if ctx.cleaning.is_going() => {
                            let piece = ctx.cleaning.piece(&ctx.db);
                            background.note(
                                "collecting old versions",
                                block_on(ctx.checkpoints.beside(piece)),
                            );
                            // Collecting much logs much.
                            if !log_failed(&ctx, &thread_dir, failed) {
                                let due = checkpoint_after(&ctx, &disk, &thread_dir);
                                block_on(ctx.checkpoints.after_job(&ctx.db, due));
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) if ctx.checkpoints.is_going() => {
                            block_on(ctx.checkpoints.until_woken());
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => timed_out = true,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    if let Some(s) = switching.take() {
                        if ctx.copies.changes_left(s.copy) > s.most_changes {
                            if s.slow_changes {
                                ctx.copies.slow_changes();
                            }
                            let _ = s.outcome.send(Switched::TooMany);
                            continue;
                        }
                        // A checkpoint writes to the files that a switch
                        // closes. It ends soon; only a compaction that has
                        // waited for a while lets the others wait for it.
                        let quiet = not_quiet(&ctx);
                        if quiet.is_none() && s.hold {
                            block_on(ctx.checkpoints.go_on(true));
                        }
                        let checkpoint = || storage_error("a checkpoint is being written");
                        let going = ctx.checkpoints.is_going();
                        match quiet.or_else(|| going.then(checkpoint)) {
                            None => {
                                match block_on(switch(
                                    &fs,
                                    &thread_dir,
                                    ctx,
                                    s,
                                    cache_pages,
                                    build_threads,
                                    &disk,
                                )) {
                                    Some(c) => ctx = c,
                                    // The database could not be opened
                                    // again; queued jobs fail as if the
                                    // thread stopped, and the next start
                                    // tries again.
                                    None => return,
                                }
                                continue;
                            }
                            Some(why) if Instant::now() >= s.until => {
                                let _ = s.outcome.send(Switched::NotYet(why));
                            }
                            Some(_) => {
                                // A backup can take minutes, so reads go
                                // on in batches beside it.
                                ctx.doc_reads.hold(s.hold && ctx.copies.len() < 2);
                                switching = Some(s);
                            }
                        }
                    }
                    // The idle work waits until the thread was idle for
                    // the whole of CHECKPOINT_IDLE.
                    if timed_out
                        && last_job.elapsed() >= CHECKPOINT_IDLE
                        && !log_failed(&ctx, &thread_dir, failed)
                    {
                        // Nothing deferred costs one read of an empty
                        // tree; a failed build leaves the indexes
                        // deferred for the next try or open.
                        if last_job.elapsed() >= BUILD_IDLE {
                            background.note(
                                "building deferred value indexes",
                                block_on(build_indexes(&ctx, &disk, &thread_dir)),
                            );
                        }
                        if ctx.db.log_since_checkpoint() > 0 {
                            ctx.checkpoints.begin_after(&ctx.db, 1);
                            // Whatever snapshots were dropped since.
                            ctx.cleaning.look();
                        }
                    }
                }
                // A checkpoint shortens recovery at the next start; the log
                // makes it safe to skip if it fails.
                block_on(ctx.checkpoints.go_on(true));
                if !log_failed(&ctx, &thread_dir, failed) {
                    let until = Instant::now() + LAST_CLEANING;
                    background.note(
                        "collecting old versions",
                        block_on(ctx.db.collect_garbage_until(|_| Instant::now() >= until)),
                    );
                    background.note(
                        "the closing checkpoint",
                        block_on(ctx.db.write_checkpoint()),
                    );
                }
            })
            .map_err(|e| storage_error(format!("cannot start a database thread: {e}")))?;
        let opened = ready_rx
            .recv()
            .unwrap_or_else(|_| Err(storage_error("the database thread stopped")));
        if let Err(e) = opened {
            let _ = thread.join();
            return Err(e);
        }
        static OPENED: AtomicU64 = AtomicU64::new(0);
        Ok(Self {
            incarnation: OPENED.fetch_add(1, Ordering::Relaxed),
            compacting: Mutex::new(None),
            ending: AtomicBool::new(false),
            dir: dir.to_path_buf(),
            jobs: Mutex::new(Some(jobs_tx)),
            wake: thread.thread().clone(),
            thread: Mutex::new(Some(thread)),
            failure,
            disk: of_worker,
        })
    }

    /// Makes the backups and compactions that run end with an error, and
    /// later ones fail, so that nobody waits minutes for them to finish.
    /// Does not wait until they have.
    pub(crate) fn end_copies(&self) {
        self.ending.store(true, Ordering::Relaxed);
    }

    /// An error when backups and compactions are to end.
    pub(crate) fn check_goes_on(&self) -> Result<(), EngineError> {
        if self.ending.load(Ordering::Relaxed) {
            return Err(storage_error("the database is being closed"));
        }
        Ok(())
    }

    /// How much of the disk stays free.
    pub(crate) fn disk(&self) -> &DiskReserve {
        &self.disk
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

    /// Asks for a compaction's copy to be put in place. The outcome comes
    /// through the channels of `switch`; jobs queued meanwhile run
    /// afterwards, on the compacted database.
    pub(crate) fn switch(&self, switch: Switch) -> Result<(), EngineError> {
        self.send(Msg::Switch(switch))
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
            .map_err(|_| storage_error("the database thread stopped"))?;
        self.wake.unpark();
        Ok(())
    }

    /// Stops the thread after its queued jobs and waits for it, so the
    /// database's files are closed when this returns. A compaction that
    /// runs ends too, and has removed its copy.
    pub(crate) fn stop(&self) {
        self.end_copies();
        drop(self.jobs.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
        drop(self.compacting.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Why a compaction's copy cannot take the place of the database now, if
/// it cannot: that closes the database, which would roll open transactions
/// back and end the snapshots of reads that are not finished.
fn not_quiet(ctx: &Ctx) -> Option<EngineError> {
    let why = if !ctx.txns.is_empty() {
        "a transaction is open"
    } else if !ctx.reads.is_empty() {
        "a streamed transformation reads it"
    } else if !ctx.pins.none_for(PinFor::Late) {
        "a query that reads documents late runs"
    } else if !ctx.pins.none_for(PinFor::Pieces) {
        "a query that reads a collection piece by piece runs"
    } else if !ctx.pins.none_for(PinFor::Results) {
        "the result of a query is still being read"
    } else if !ctx.doc_reads.is_empty() {
        "a query reads documents"
    } else if !ctx.checks.is_empty() {
        "its indexes are checked"
    } else if ctx.copies.len() > 1 {
        "a backup copies it"
    } else {
        return None;
    };
    Some(storage_error(format!(
        "the database cannot be compacted while {why}"
    )))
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
    disk: &DiskReserve,
) -> Result<Ctx, EngineError> {
    let config = db_config(cache_pages);
    let creating = matches!(open, Open::Create(_));
    let again = matches!(open, Open::Again);
    let db = match open {
        Open::Create(id) => Database::create(fs, dir, id, config).await,
        Open::Existing | Open::Again => Database::open(fs, dir, config).await,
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
    let clock = Rc::new(SystemClock);
    let opened = if again {
        Catalog::open_unbuilt(&db, clock, build_threads).await
    } else {
        // Indexes that a bulk import left to be built wait if the disk has
        // no room for them: that must not keep the database closed.
        let room = |space| disk.check(dir, space).is_ok();
        Catalog::open_if_room(&db, clock, build_threads, room).await
    };
    let catalog =
        opened.map_err(|e| storage_error(format!("catalog in {}: {e}", dir.display())))?;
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
        checks: crate::check::OpenChecks::default(),
        turns: crate::turns::Turns::default(),
        cleaning: Cleaning::new(),
        checkpoints: Checkpoints::default(),
    })
}

/// Builds the indexes that bulk imports left to be built, if the disk has
/// room for them.
pub(crate) async fn build_indexes(
    ctx: &Ctx,
    disk: &DiskReserve,
    dir: &Path,
) -> Result<(), EngineError> {
    let Some(space) = ctx.catalog.build_space().await.map_err(catalog_error)? else {
        return Ok(());
    };
    disk.check(dir, space).map_err(|mut e| {
        e.message.push_str(
            ". The documents are stored. They are found without their indexes, more slowly, \
             and the indexes are built by themselves once there is room",
        );
        e
    })?;
    ctx.catalog
        .build_value_indexes()
        .await
        .map_err(catalog_error)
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

/// Puts a compaction's copy in place of the database: reads the last
/// changes for it, waits until the compaction's thread has finished it,
/// closes the database and opens it again, which swaps the copy in.
/// Returns the database to go on with, or `None` if it could not be opened
/// again.
async fn switch(
    fs: &PoolFs,
    dir: &Path,
    ctx: Ctx,
    s: Switch,
    cache_pages: usize,
    build_threads: usize,
    disk: &DiskReserve,
) -> Option<Ctx> {
    let error = |e: TxnError| storage_error(format!("compacting {}: {e}", dir.display()));
    let mut reader = match ctx.copies.take(s.copy) {
        Ok(reader) => reader,
        Err(e) => {
            let _ = s.outcome.send(Switched::Failed(e));
            return Some(ctx);
        }
    };
    let failed = match reader.last_changes().await {
        Err(TxnError::Busy(why)) => {
            ctx.copies.put(s.copy, reader);
            let _ = s.outcome.send(Switched::NotYet(error(TxnError::Busy(why))));
            return Some(ctx);
        }
        Err(e) => Some(error(e)),
        Ok(changes) => {
            // The compaction's thread puts them into the copy.
            let copied = match s.changes.send(changes) {
                Ok(()) => s.copied.recv().ok(),
                Err(_) => None,
            };
            match copied {
                Some(copy) => ctx.db.use_copy(fs, &copy).await.err().map(error),
                None => Some(storage_error("the copy could not be finished")),
            }
        }
    };
    drop(reader);
    ctx.copies.close(s.copy);
    ctx.doc_reads.hold(false);
    // If what marks the copy cannot be taken back, the database is opened
    // again as after a success: that swaps the copy in, or goes on as is.
    let failed = match failed {
        Some(e) if ctx.db.go_on_without_copy(fs).await.is_ok() => {
            let _ = remove_copy(dir);
            let _ = s.outcome.send(Switched::Failed(e));
            return Some(ctx);
        }
        failed => failed,
    };
    // Every file must be closed before the copy's files replace them.
    drop(ctx);
    let old = OldFiles::keep(dir);
    let (ctx, outcome) =
        match open_database(fs, dir, Open::Again, cache_pages, build_threads, disk).await {
            Ok(ctx) => (
                Some(ctx),
                failed.map_or(Switched::Done(old), Switched::Failed),
            ),
            Err(e) => (None, Switched::Failed(e)),
        };
    let _ = s.outcome.send(outcome);
    ctx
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
