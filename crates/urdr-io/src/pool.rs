//! The portable thread-pool backend.
//!
//! Blocking system calls run on a fixed pool of worker threads; each call
//! returns a future that completes when its worker finishes. It works on
//! every platform and is the fallback where io_uring is unavailable.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::file::{BufResult, File, Fs, OpenOptions, check_aligned, poisoned_error};
use crate::{IoBuf, oneshot, platform};

type Job = Box<dyn FnOnce() + Send>;

pub(crate) struct Pool {
    sender: Mutex<Option<mpsc::Sender<Job>>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Pool {
    fn new(threads: usize) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let mut workers = Vec::new();
        for i in 0..threads.max(1) {
            let rx = Arc::clone(&rx);
            let handle = std::thread::Builder::new()
                .name(format!("urdr-io-{i}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                            guard.recv()
                        };
                        match job {
                            Ok(job) => job(),
                            Err(_) => break, // pool shut down
                        }
                    }
                })?;
            workers.push(handle);
        }
        Ok(Self {
            sender: Mutex::new(Some(tx)),
            workers: Mutex::new(workers),
        })
    }

    /// Runs `f` on a worker and returns its result.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> io::Result<T> {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move || tx.send(f()));
        {
            let sender = self.sender.lock().unwrap_or_else(|e| e.into_inner());
            match sender.as_ref() {
                Some(s) => s
                    .send(job)
                    .map_err(|_| io::Error::other("I/O thread pool has shut down"))?,
                None => return Err(io::Error::other("I/O thread pool has shut down")),
            }
        }
        rx.await
            .ok_or_else(|| io::Error::other("I/O worker exited before completing the request"))
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // Closing the channel stops the workers once queued jobs finish.
        self.sender.lock().unwrap_or_else(|e| e.into_inner()).take();
        let workers = std::mem::take(&mut *self.workers.lock().unwrap_or_else(|e| e.into_inner()));
        let current = std::thread::current().id();
        for w in workers {
            // The last reference may be dropped on a worker itself; never
            // join the current thread.
            if w.thread().id() != current {
                let _ = w.join();
            }
        }
    }
}

/// A file system whose calls run on a pool of worker threads.
#[derive(Clone)]
pub struct PoolFs {
    pub(crate) pool: Arc<Pool>,
}

impl std::fmt::Debug for PoolFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoolFs").finish_non_exhaustive()
    }
}

impl PoolFs {
    /// Starts a pool with `threads` workers (at least one).
    pub fn new(threads: usize) -> io::Result<Self> {
        Ok(Self {
            pool: Arc::new(Pool::new(threads)?),
        })
    }
}

/// A file opened through [`PoolFs`].
#[derive(Debug)]
pub struct PoolFile {
    inner: Arc<FileInner>,
    pool: Arc<Pool>,
}

#[derive(Debug)]
struct FileInner {
    file: fs::File,
    direct: bool,
    poisoned: AtomicBool,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool").finish_non_exhaustive()
    }
}

impl Fs for PoolFs {
    type File = PoolFile;

    async fn open(&self, path: &Path, options: OpenOptions) -> io::Result<PoolFile> {
        let path = path.to_path_buf();
        let (file, direct) = self
            .pool
            .run(move || platform::open(&path, options))
            .await??;
        Ok(PoolFile {
            inner: Arc::new(FileInner {
                file,
                direct,
                poisoned: AtomicBool::new(false),
            }),
            pool: Arc::clone(&self.pool),
        })
    }

    async fn remove(&self, path: &Path) -> io::Result<()> {
        let path = path.to_path_buf();
        self.pool.run(move || fs::remove_file(path)).await?
    }

    async fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let (from, to): (PathBuf, PathBuf) = (from.to_path_buf(), to.to_path_buf());
        self.pool.run(move || fs::rename(from, to)).await?
    }

    async fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        let dir = dir.to_path_buf();
        self.pool.run(move || platform::sync_dir(&dir)).await?
    }
}

impl PoolFile {
    fn check_writable(&self) -> io::Result<()> {
        if self.inner.poisoned.load(Ordering::Acquire) {
            Err(poisoned_error())
        } else {
            Ok(())
        }
    }
}

impl File for PoolFile {
    async fn read_at(&self, mut buf: IoBuf, offset: u64) -> BufResult {
        if let Err(e) = check_aligned(offset, buf.len()) {
            return (buf, Err(e));
        }
        let inner = Arc::clone(&self.inner);
        let len = buf.len();
        let res = self
            .pool
            .run(move || {
                let r = platform::read_exact_at(&inner.file, buf.as_mut_slice(), offset);
                (buf, r)
            })
            .await;
        match res {
            Ok(done) => done,
            Err(e) => (IoBuf::with_len(len), Err(e)),
        }
    }

    async fn write_at(&self, buf: IoBuf, offset: u64) -> BufResult {
        if let Err(e) = check_aligned(offset, buf.len()) {
            return (buf, Err(e));
        }
        if let Err(e) = self.check_writable() {
            return (buf, Err(e));
        }
        let inner = Arc::clone(&self.inner);
        let len = buf.len();
        let res = self
            .pool
            .run(move || {
                let r = platform::write_all_at(&inner.file, buf.as_slice(), offset);
                (buf, r)
            })
            .await;
        match res {
            Ok(done) => done,
            Err(e) => (IoBuf::with_len(len), Err(e)),
        }
    }

    async fn write_each(&self, bufs: Vec<(IoBuf, u64)>) -> io::Result<()> {
        for (buf, offset) in &bufs {
            check_aligned(*offset, buf.len())?;
        }
        self.check_writable()?;
        let inner = Arc::clone(&self.inner);
        // One job for all: the worker goes on with the next while the
        // caller's thread is busy.
        self.pool
            .run(move || {
                bufs.iter().try_for_each(|(buf, offset)| {
                    platform::write_all_at(&inner.file, buf.as_slice(), *offset)
                })
            })
            .await?
    }

    async fn sync_data(&self) -> io::Result<()> {
        self.check_writable()?;
        let inner = Arc::clone(&self.inner);
        let result = self
            .pool
            .run(move || {
                let r = platform::sync_data(&inner.file);
                if r.is_err() {
                    // The OS may have dropped the dirty data; never let a
                    // later sync report success for it.
                    inner.poisoned.store(true, Ordering::Release);
                }
                r
            })
            .await;
        match result {
            Ok(r) => r,
            Err(e) => {
                self.inner.poisoned.store(true, Ordering::Release);
                Err(e)
            }
        }
    }

    async fn set_len(&self, len: u64) -> io::Result<()> {
        check_aligned(len, 0)?;
        self.check_writable()?;
        let inner = Arc::clone(&self.inner);
        self.pool.run(move || inner.file.set_len(len)).await?
    }

    async fn size(&self) -> io::Result<u64> {
        let inner = Arc::clone(&self.inner);
        self.pool
            .run(move || inner.file.metadata().map(|m| m.len()))
            .await?
    }

    fn is_direct(&self) -> bool {
        self.inner.direct
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use super::*;
    use crate::DirectIo;
    use std::pin::pin;
    use std::task::{Context, Poll, Wake, Waker};

    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<T>(fut: impl std::future::Future<Output = T>) -> T {
        let mut fut = pin!(fut);
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::park();
        }
    }

    /// A poisoned file refuses writes, length changes and syncs, but can
    /// still be read for recovery. (A real failed sync cannot be provoked on
    /// a healthy disk; the simulated disk covers that path end to end.)
    #[test]
    fn poisoned_file_refuses_writes() {
        let dir = std::env::temp_dir().join(format!("urdr-io-poison-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fs = PoolFs::new(1).unwrap();
        let f = block_on(fs.open(
            &dir.join("data"),
            OpenOptions {
                create: true,
                direct: DirectIo::Off,
            },
        ))
        .unwrap();
        let (_, r) = block_on(f.write_at(IoBuf::zeroed(1), 0));
        r.unwrap();
        f.inner.poisoned.store(true, Ordering::Release);
        let (_, r) = block_on(f.write_at(IoBuf::zeroed(1), 0));
        assert!(r.is_err());
        assert!(block_on(f.sync_data()).is_err());
        assert!(block_on(f.set_len(0)).is_err());
        let (_, r) = block_on(f.read_at(IoBuf::zeroed(1), 0));
        r.unwrap();
        drop(f);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
