//! One thread per open database.
//!
//! A [`urdr_txn::Database`] is neither `Send` nor `Sync`: it lives on one
//! thread and is driven by futures. Each database therefore gets its own
//! thread that runs one job at a time to completion, and callers on other
//! threads hand it jobs and wait for the answer.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, JoinHandle, Thread};

use urdr_catalog::Catalog;
use urdr_io::PoolFs;
use urdr_txn::{Database, DbConfig, SystemClock};

use crate::error::EngineError;
use crate::keys::XQueryKeys;
use crate::resources::storage_error;

/// What a job sees: the open database and its catalog.
pub(crate) struct Ctx {
    pub(crate) db: Database<PoolFs>,
    pub(crate) catalog: Catalog<PoolFs>,
}

/// A future that runs on a database thread.
pub(crate) type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

type Job = Box<dyn for<'a> FnOnce(&'a Ctx) -> LocalFuture<'a, ()> + Send>;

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
    dir: PathBuf,
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Worker {
    /// Starts a thread for the database in `dir` and waits until it is
    /// open.
    pub(crate) fn start(fs: &PoolFs, dir: &Path, open: Open) -> Result<Self, EngineError> {
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), EngineError>>(1);
        let fs = fs.clone();
        let thread_dir = dir.to_path_buf();
        let thread = thread::Builder::new()
            .name(format!("urdr-db {}", dir.display()))
            .spawn(move || {
                let ctx = match block_on(open_database(&fs, &thread_dir, open)) {
                    Ok(ctx) => {
                        let _ = ready_tx.send(Ok(()));
                        ctx
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while let Ok(job) = jobs_rx.recv() {
                    block_on(job(&ctx));
                }
                // A checkpoint shortens recovery at the next start; the log
                // makes it safe to skip if it fails.
                let _ = block_on(ctx.db.checkpoint());
            })
            .map_err(|e| storage_error(format!("cannot start a database thread: {e}")))?;
        let opened = ready_rx
            .recv()
            .unwrap_or_else(|_| Err(storage_error("the database thread stopped")));
        if let Err(e) = opened {
            let _ = thread.join();
            return Err(e);
        }
        Ok(Self {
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
        let (tx, rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |ctx| {
            Box::pin(async move {
                let _ = tx.send(f(ctx).await);
            })
        });
        let sender = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| storage_error("the database is closed"))?;
        sender
            .send(job)
            .map_err(|_| storage_error("the database thread stopped"))?;
        rx.recv()
            .unwrap_or_else(|_| Err(storage_error("the database thread stopped")))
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

async fn open_database(fs: &PoolFs, dir: &Path, open: Open) -> Result<Ctx, EngineError> {
    let config = DbConfig::default();
    let db = match open {
        Open::Create(id) => Database::create(fs, dir, id, config).await,
        Open::Existing => Database::open(fs, dir, config).await,
    }
    .map_err(|e| storage_error(format!("database in {}: {e}", dir.display())))?;
    let catalog = Catalog::open(&db, Rc::new(SystemClock))
        .await
        .map_err(|e| storage_error(format!("catalog in {}: {e}", dir.display())))?;
    // Key expressions of declared indexes are XQuery (decision 51).
    catalog.set_key_evaluator(Rc::new(XQueryKeys::default()));
    Ok(Ctx { db, catalog })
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
fn block_on<F: Future>(future: F) -> F::Output {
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
