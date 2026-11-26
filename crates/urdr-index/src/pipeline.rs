//! Work on helper threads whose results come back in a fixed order, at a
//! fixed point, for index builds (decision `parallel-builds`).
//!
//! The database's thread owns its storage, so a build keeps reading and
//! writing there and hands work that needs no storage, such as decoding a
//! document or finding its index entries, to a [`Pipeline`]. Each job's
//! result comes back exactly `window` jobs later, waiting for it if need
//! be, also when there are no helpers and the caller's thread does the
//! work itself. The build then makes the same storage calls in the same
//! order whatever the number of threads and however fast they run, so
//! what it stores is the same and a simulated run replays exactly.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use urdr_nodestore::{EncodedDocument, NameTable, StoredDocument};

use crate::path::IndexError;

/// Most threads a [`Pipeline`] uses by default, the caller's included.
pub const MAX_PIPELINE_THREADS: usize = 8;

/// The threads a [`Pipeline`] uses by default, the caller's included: as
/// many as the machine runs at once, up to [`MAX_PIPELINE_THREADS`].
pub fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_PIPELINE_THREADS)
}

/// The stack of a [`Pipeline`]'s helper threads: what the server gives
/// the threads that run queries. A helper may evaluate the key
/// expressions of a range index, which are queries: evaluating one
/// recurses once for each level it nests, and a key whose function calls
/// itself could overflow the 2 MiB of a default thread, which aborts the
/// whole process. Only the pages a thread touches use memory.
pub const HELPER_STACK: usize = 16 << 20;

thread_local! {
    /// Whether this thread is a helper of a [`Pipeline`].
    static HELPER: Cell<bool> = const { Cell::new(false) };
}

/// The stack of the calling thread if it is a helper thread of a
/// [`Pipeline`] ([`HELPER_STACK`]), `None` on any other thread. A key
/// evaluator made on a helper thread ([`crate::KeyEvaluator::for_threads`])
/// can so tell its query evaluator how much stack it has; the caller's
/// thread, which does the work when there are no helpers, is not the
/// pipeline's to speak for.
pub fn helper_stack() -> Option<usize> {
    HELPER.with(Cell::get).then_some(HELPER_STACK)
}

/// A document an index build reads: decoded already, or as stored
/// ([`NodeStore::read_encoded`](urdr_nodestore::NodeStore::read_encoded))
/// with the names to decode it, so a helper thread decodes it.
#[derive(Debug, Clone)]
pub enum BuildDoc {
    /// A decoded document.
    Decoded(Arc<StoredDocument>),
    /// A document as stored, with a name table read after the snapshot it
    /// was read from.
    Encoded(EncodedDocument, NameTable),
}

impl BuildDoc {
    /// The document ID in the node store.
    pub fn doc_id(&self) -> u64 {
        match self {
            Self::Decoded(d) => d.doc_id(),
            Self::Encoded(e, _) => e.doc_id(),
        }
    }

    /// The decoded document.
    ///
    /// # Errors
    /// A damaged document, or a name the table does not have.
    pub fn decode(self) -> crate::Result<Arc<StoredDocument>> {
        match self {
            Self::Decoded(d) => Ok(d),
            Self::Encoded(e, names) => e.decode(&names).map(Arc::new).map_err(IndexError::from),
        }
    }
}

impl From<Arc<StoredDocument>> for BuildDoc {
    fn from(doc: Arc<StoredDocument>) -> Self {
        Self::Decoded(doc)
    }
}

impl From<&Arc<StoredDocument>> for BuildDoc {
    fn from(doc: &Arc<StoredDocument>) -> Self {
        Self::Decoded(Arc::clone(doc))
    }
}

impl From<StoredDocument> for BuildDoc {
    fn from(doc: StoredDocument) -> Self {
        Self::Decoded(Arc::new(doc))
    }
}

/// A job's work panicked, or the helpers stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipelineFailed;

impl fmt::Display for PipelineFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a build helper thread failed")
    }
}

impl std::error::Error for PipelineFailed {}

type Work<S, J, R> = dyn Fn(&mut S, J) -> R + Send + Sync;

/// Jobs handed to helper threads, their results taken back in the order
/// the jobs came, each a fixed number of jobs later (see the
/// [module](self) documentation).
pub struct Pipeline<S, J, R> {
    window: u64,
    work: Arc<Work<S, J, R>>,
    /// The caller's own state, when no helper runs.
    state: S,
    helpers: Option<Helpers<J, R>>,
    /// Jobs handed over, and how many of their results are taken.
    sent: u64,
    taken: u64,
    /// Results not taken yet, by job number.
    waiting: BTreeMap<u64, Result<R, PipelineFailed>>,
}

struct Helpers<J, R> {
    /// Closed to stop them.
    jobs: Option<Sender<(u64, J)>>,
    done: Receiver<(u64, Result<R, PipelineFailed>)>,
    threads: Vec<JoinHandle<()>>,
}

impl<J, R> Drop for Helpers<J, R> {
    fn drop(&mut self) {
        // Closing the channel ends each helper once the jobs sent are done.
        self.jobs = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl<S, J, R> fmt::Debug for Pipeline<S, J, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pipeline")
            .field("window", &self.window)
            .field(
                "helpers",
                &self.helpers.as_ref().map_or(0, |h| h.threads.len()),
            )
            .field("in_flight", &(self.sent - self.taken))
            .finish_non_exhaustive()
    }
}

impl<S, J, R> Pipeline<S, J, R>
where
    S: Default + Send + 'static,
    J: Send + 'static,
    R: Send + 'static,
{
    /// A pipeline doing `work` on up to `threads` threads, the caller's
    /// included: with one, or when no thread starts, the caller's thread
    /// does each job when it is handed over. Each helper thread keeps its
    /// own state for `work`. Each result comes back `window` jobs after
    /// its job (at least 1).
    pub fn new(
        threads: usize,
        window: usize,
        name: &str,
        work: impl Fn(&mut S, J) -> R + Send + Sync + 'static,
    ) -> Self {
        let work: Arc<Work<S, J, R>> = Arc::new(work);
        let helpers = if threads > 1 {
            Helpers::start(threads - 1, name, &work)
        } else {
            None
        };
        Self {
            window: window.max(1) as u64,
            work,
            state: S::default(),
            helpers,
            sent: 0,
            taken: 0,
            waiting: BTreeMap::new(),
        }
    }

    /// Hands `job` over, and returns the result of the job handed over
    /// `window` jobs before it, if there is one, waiting for it if need
    /// be.
    ///
    /// # Errors
    /// [`PipelineFailed`] if that job's work panicked or the helpers
    /// stopped.
    pub fn push(&mut self, job: J) -> Result<Option<R>, PipelineFailed> {
        let n = self.sent;
        match &self.helpers {
            Some(h) => {
                let sent = h.jobs.as_ref().is_some_and(|j| j.send((n, job)).is_ok());
                if !sent {
                    return Err(PipelineFailed);
                }
            }
            None => {
                let r = run(&*self.work, &mut self.state, job);
                self.waiting.insert(n, r);
            }
        }
        self.sent += 1;
        if self.sent - self.taken > self.window {
            self.take_next().map(Some)
        } else {
            Ok(None)
        }
    }

    /// Takes the result of the earliest job whose result is not taken
    /// yet, waiting for it if need be; `None` once all are taken.
    ///
    /// # Errors
    /// [`PipelineFailed`] if that job's work panicked or the helpers
    /// stopped.
    pub fn take_next(&mut self) -> Result<R, PipelineFailed> {
        let n = self.taken;
        if n == self.sent {
            return Err(PipelineFailed);
        }
        loop {
            if let Some(r) = self.waiting.remove(&n) {
                self.taken += 1;
                return r;
            }
            let h = self.helpers.as_ref().ok_or(PipelineFailed)?;
            let (k, r) = h.done.recv().map_err(|_| PipelineFailed)?;
            self.waiting.insert(k, r);
        }
    }

    /// How many results are not taken yet.
    pub fn pending(&self) -> usize {
        (self.sent - self.taken) as usize
    }
}

/// Does one job, turning a panic into [`PipelineFailed`].
fn run<S: Default, J, R>(work: &Work<S, J, R>, state: &mut S, job: J) -> Result<R, PipelineFailed> {
    catch_unwind(AssertUnwindSafe(|| work(state, job))).map_err(|_| {
        // The state may be half changed.
        *state = S::default();
        PipelineFailed
    })
}

impl<J: Send + 'static, R: Send + 'static> Helpers<J, R> {
    /// Starts up to `n` helpers; `None` if none starts.
    fn start<S: Default + Send + 'static>(
        n: usize,
        name: &str,
        work: &Arc<Work<S, J, R>>,
    ) -> Option<Self> {
        let (jobs, job_rx) = mpsc::channel::<(u64, J)>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (done_tx, done) = mpsc::channel();
        let threads: Vec<JoinHandle<()>> = (0..n)
            .filter_map(|_| {
                let work = Arc::clone(work);
                let job_rx = Arc::clone(&job_rx);
                let done_tx = done_tx.clone();
                std::thread::Builder::new()
                    .name(name.into())
                    .stack_size(HELPER_STACK)
                    .spawn(move || help(&*work, &job_rx, &done_tx))
                    .ok()
            })
            .collect();
        if threads.is_empty() {
            return None;
        }
        Some(Self {
            jobs: Some(jobs),
            done,
            threads,
        })
    }
}

/// A helper thread: does the jobs it gets until the channel closes or no
/// one takes the results.
fn help<S: Default, J, R>(
    work: &Work<S, J, R>,
    jobs: &Mutex<Receiver<(u64, J)>>,
    done: &Sender<(u64, Result<R, PipelineFailed>)>,
) {
    HELPER.with(|helper| helper.set(true));
    let mut state = S::default();
    loop {
        let job = match jobs.lock() {
            Ok(rx) => rx.recv(),
            Err(_) => return,
        };
        let Ok((n, job)) = job else {
            return;
        };
        if done.send((n, run(work, &mut state, job))).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use super::*;

    /// Results come back in order, each `window` jobs after its job,
    /// however many threads do the work.
    #[test]
    fn results_come_back_in_order_a_window_later() {
        for threads in [1, 2, 4] {
            for window in [1, 3] {
                let mut p: Pipeline<u64, u64, (u64, u64)> =
                    Pipeline::new(threads, window, "test", |count, n| {
                        *count += 1;
                        // Later jobs finish sooner.
                        std::thread::sleep(std::time::Duration::from_micros(200 - 10 * (n % 20)));
                        (n, n * n)
                    });
                let mut got = Vec::new();
                for n in 0..50u64 {
                    let r = p.push(n).unwrap();
                    assert_eq!(r.is_some(), n >= window as u64, "{threads} threads");
                    got.extend(r);
                    assert!(p.pending() <= window);
                }
                while p.pending() > 0 {
                    got.push(p.take_next().unwrap());
                }
                assert!(p.take_next().is_err());
                assert_eq!(got, (0..50).map(|n| (n, n * n)).collect::<Vec<_>>());
            }
        }
    }

    /// Uses `bytes` of stack below its caller, or up to three times
    /// that in a debug build, which keeps copies of the filler.
    #[inline(never)]
    fn dig(bytes: usize) -> usize {
        let filler = std::hint::black_box([1u8; 4096]);
        let below = if bytes > filler.len() {
            dig(bytes - filler.len())
        } else {
            0
        };
        below + usize::from(*std::hint::black_box(&filler).last().unwrap())
    }

    /// A helper thread has [`HELPER_STACK`] and knows it; the caller's
    /// thread, which does the work when there are no helpers, is told
    /// nothing about its stack.
    #[test]
    fn helper_threads_have_the_stack_they_say() {
        assert_eq!(helper_stack(), None);
        let work = |(): &mut (), bytes: usize| (helper_stack(), dig(bytes));
        // Two threads are the caller and one helper, which does the jobs.
        let mut helped: Pipeline<(), usize, (Option<usize>, usize)> =
            Pipeline::new(2, 1, "test", work);
        // A quarter of the stack, at the least: twice what a thread has
        // that is given no stack size.
        helped.push(HELPER_STACK / 4).unwrap();
        let (says, dug) = helped.take_next().unwrap();
        assert_eq!(says, Some(HELPER_STACK));
        assert_eq!(dug, HELPER_STACK / 4 / 4096);
        // One thread is the caller alone.
        let mut alone: Pipeline<(), usize, (Option<usize>, usize)> =
            Pipeline::new(1, 1, "test", work);
        alone.push(4096).unwrap();
        assert_eq!(alone.take_next().unwrap().0, None);
        assert_eq!(helper_stack(), None);
    }

    /// A job that panics fails when its result is taken; the others
    /// still come back.
    #[test]
    fn a_panic_is_an_error_not_a_hang() {
        for threads in [1, 3] {
            let mut p: Pipeline<(), u32, u32> = Pipeline::new(threads, 2, "test", |_, n| {
                assert!(n != 3, "job 3 fails");
                n
            });
            let mut got = Vec::new();
            for n in 0..6 {
                got.push(p.push(n));
            }
            while p.pending() > 0 {
                got.push(p.take_next().map(Some));
            }
            let want: Vec<Result<Option<u32>, PipelineFailed>> = vec![
                Ok(None),
                Ok(None),
                Ok(Some(0)),
                Ok(Some(1)),
                Ok(Some(2)),
                Err(PipelineFailed),
                Ok(Some(4)),
                Ok(Some(5)),
            ];
            assert_eq!(got, want, "{threads} threads");
        }
    }
}
