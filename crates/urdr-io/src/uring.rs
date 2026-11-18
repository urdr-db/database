//! The io_uring backend (Linux).
//!
//! Reads, writes and durable flushes go through one io_uring per
//! [`UringFs`], driven by a dedicated ring thread. Opening, renaming,
//! removing, directory flushes, `set_len` and `size` are rare and run on a
//! small thread pool, as in [`PoolFs`](crate::PoolFs).
//!
//! Callers enqueue requests on a channel and wake the ring thread through
//! an eventfd that the ring itself watches. Every in-flight request owns its
//! buffer and holds a reference to its file, so neither can be freed or
//! reused while the kernel works on them, even if the caller's future is
//! dropped.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use io_uring::{IoUring, opcode, squeue, types};

use crate::file::{BufResult, File, Fs, OpenOptions, check_aligned, poisoned_error};
use crate::pool::PoolFs;
use crate::{IoBuf, oneshot, platform};

/// `user_data` reserved for the eventfd wake-up read.
const WAKE: u64 = u64::MAX;

enum Op {
    Read { buf: IoBuf, offset: u64 },
    Write { buf: IoBuf, offset: u64 },
    SyncData,
}

enum Done {
    Buf(IoBuf, io::Result<()>),
    Unit(io::Result<()>),
}

struct Request {
    file: Arc<fs::File>,
    op: Op,
    done: oneshot::Sender<Done>,
}

/// A request the kernel is working on. `progress` counts bytes already
/// transferred, for resubmitting after a short read or write.
struct InFlight {
    req: Request,
    progress: usize,
}

struct Ring {
    requests: Mutex<Option<mpsc::Sender<Request>>>,
    wake: fs::File,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Ring {
    fn start(entries: u32) -> io::Result<Arc<Self>> {
        let ring = IoUring::new(entries)?;
        // SAFETY: `eventfd` takes no pointers; we check the result before use.
        let efd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) };
        if efd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `efd` is a freshly created descriptor that nothing else
        // owns; `OwnedFd` takes sole ownership and closes it on drop.
        let efd = unsafe { OwnedFd::from_raw_fd(efd) };
        let wake = fs::File::from(efd.try_clone()?);
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("urdr-io-uring".into())
            .spawn(move || ring_thread(ring, efd, rx))?;
        Ok(Arc::new(Self {
            requests: Mutex::new(Some(tx)),
            wake,
            thread: Mutex::new(Some(thread)),
        }))
    }

    async fn submit(&self, file: Arc<fs::File>, op: Op) -> io::Result<Done> {
        let (tx, rx) = oneshot::channel();
        {
            let guard = self.requests.lock().unwrap_or_else(|e| e.into_inner());
            let sender = guard
                .as_ref()
                .ok_or_else(|| io::Error::other("io_uring ring has shut down"))?;
            sender
                .send(Request { file, op, done: tx })
                .map_err(|_| io::Error::other("io_uring ring thread has exited"))?;
        }
        (&self.wake).write_all(&1u64.to_ne_bytes())?;
        rx.await
            .ok_or_else(|| io::Error::other("io_uring ring thread dropped a request"))
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // Closing the channel and waking the thread makes it finish the
        // requests in flight and exit.
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let _ = (&self.wake).write_all(&1u64.to_ne_bytes());
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
    }
}

/// Builds the submission entry for the remaining part of a request.
fn entry(req: &mut InFlight, user_data: u64) -> squeue::Entry {
    let fd = types::Fd(req.req.file.as_raw_fd());
    let progress = req.progress;
    match &mut req.req.op {
        Op::Read { buf, offset } => {
            let rest = &mut buf.as_mut_slice()[progress..];
            opcode::Read::new(fd, rest.as_mut_ptr(), rest.len() as u32)
                .offset(*offset + progress as u64)
                .build()
        }
        Op::Write { buf, offset } => {
            let rest = &buf.as_slice()[progress..];
            opcode::Write::new(fd, rest.as_ptr(), rest.len() as u32)
                .offset(*offset + progress as u64)
                .build()
        }
        Op::SyncData => opcode::Fsync::new(fd)
            .flags(types::FsyncFlags::DATASYNC)
            .build(),
    }
    .user_data(user_data)
}

fn finish(flight: InFlight, result: io::Result<()>) {
    let InFlight { req, .. } = flight;
    let done = match req.op {
        Op::Read { buf, .. } | Op::Write { buf, .. } => Done::Buf(buf, result),
        Op::SyncData => Done::Unit(result),
    };
    req.done.send(done);
}

/// Pushes one entry, submitting first if the submission queue is full.
fn push(ring: &mut IoUring, e: &squeue::Entry) -> io::Result<()> {
    loop {
        // SAFETY: every entry we push points either at the wake buffer, which
        // lives for the whole ring thread, or into an `IoBuf` held in the
        // `in_flight` map until its completion arrives; the file descriptor
        // stays open because the map also holds an `Arc` to its file. Both
        // therefore outlive the kernel's use of them.
        let pushed = unsafe { ring.submission().push(e) };
        if pushed.is_ok() {
            return Ok(());
        }
        ring.submit()?;
    }
}

fn ring_thread(mut ring: IoUring, efd: OwnedFd, rx: mpsc::Receiver<Request>) {
    let wake_fd: RawFd = efd.as_raw_fd();
    let mut wake_buf = Box::new([0u8; 8]);
    let wake_entry = |buf: &mut [u8; 8]| {
        opcode::Read::new(types::Fd(wake_fd), buf.as_mut_ptr(), 8)
            .build()
            .user_data(WAKE)
    };
    let mut in_flight: HashMap<u64, InFlight> = HashMap::new();
    let mut next_id: u64 = 0;
    let mut closed = false;

    if push(&mut ring, &wake_entry(&mut wake_buf)).is_err() {
        return;
    }
    loop {
        if let Err(e) = ring.submit_and_wait(1) {
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            // The ring is unusable: fail everything in flight and stop.
            for (_, f) in in_flight.drain() {
                finish(f, Err(io::Error::new(e.kind(), e.to_string())));
            }
            return;
        }
        let completions: Vec<(u64, i32)> = ring
            .completion()
            .map(|c| (c.user_data(), c.result()))
            .collect();
        for (user_data, result) in completions {
            if user_data == WAKE {
                loop {
                    match rx.try_recv() {
                        Ok(req) => {
                            let id = next_id;
                            next_id = next_id.wrapping_add(1) % WAKE;
                            let mut flight = InFlight { req, progress: 0 };
                            let e = entry(&mut flight, id);
                            in_flight.insert(id, flight);
                            if let Err(err) = push(&mut ring, &e) {
                                if let Some(f) = in_flight.remove(&id) {
                                    finish(f, Err(err));
                                }
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            closed = true;
                            break;
                        }
                    }
                }
                if !closed && push(&mut ring, &wake_entry(&mut wake_buf)).is_err() {
                    closed = true;
                }
                continue;
            }
            let Some(mut flight) = in_flight.remove(&user_data) else {
                continue;
            };
            if result < 0 {
                if result == -libc::EINTR || result == -libc::EAGAIN {
                    let e = entry(&mut flight, user_data);
                    in_flight.insert(user_data, flight);
                    if let Err(err) = push(&mut ring, &e) {
                        if let Some(f) = in_flight.remove(&user_data) {
                            finish(f, Err(err));
                        }
                    }
                } else {
                    finish(flight, Err(io::Error::from_raw_os_error(-result)));
                }
                continue;
            }
            let n = result as usize;
            let total = match &flight.req.op {
                Op::Read { buf, .. } | Op::Write { buf, .. } => buf.len(),
                Op::SyncData => 0,
            };
            if total == 0 {
                finish(flight, Ok(()));
                continue;
            }
            if n == 0 {
                let err = match flight.req.op {
                    Op::Read { .. } => io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "read past the end of the file",
                    ),
                    _ => io::Error::new(io::ErrorKind::WriteZero, "wrote zero bytes"),
                };
                finish(flight, Err(err));
                continue;
            }
            flight.progress += n;
            if flight.progress >= total {
                finish(flight, Ok(()));
            } else {
                let e = entry(&mut flight, user_data);
                in_flight.insert(user_data, flight);
                if let Err(err) = push(&mut ring, &e) {
                    if let Some(f) = in_flight.remove(&user_data) {
                        finish(f, Err(err));
                    }
                }
            }
        }
        if closed && in_flight.is_empty() {
            return;
        }
    }
}

/// A file system whose reads, writes and flushes go through io_uring.
#[derive(Clone)]
pub struct UringFs {
    ring: Arc<Ring>,
    meta: PoolFs,
}

impl std::fmt::Debug for UringFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UringFs").finish_non_exhaustive()
    }
}

impl UringFs {
    /// Sets up a ring with room for `entries` submissions at once. Fails
    /// where io_uring is unavailable (old kernels, seccomp profiles that
    /// block it, `kernel.io_uring_disabled`); use [`PoolFs`] there.
    pub fn new(entries: u32) -> io::Result<Self> {
        Ok(Self {
            ring: Ring::start(entries)?,
            meta: PoolFs::new(1)?,
        })
    }
}

/// A file opened through [`UringFs`].
pub struct UringFile {
    file: Arc<fs::File>,
    direct: bool,
    poisoned: Arc<AtomicBool>,
    ring: Arc<Ring>,
    meta: PoolFs,
}

impl std::fmt::Debug for UringFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UringFile")
            .field("direct", &self.direct)
            .finish_non_exhaustive()
    }
}

impl Fs for UringFs {
    type File = UringFile;

    async fn open(&self, path: &Path, options: OpenOptions) -> io::Result<UringFile> {
        let path = path.to_path_buf();
        let (file, direct) = self
            .meta
            .pool
            .run(move || platform::open(&path, options))
            .await??;
        Ok(UringFile {
            file: Arc::new(file),
            direct,
            poisoned: Arc::new(AtomicBool::new(false)),
            ring: Arc::clone(&self.ring),
            meta: self.meta.clone(),
        })
    }

    async fn remove(&self, path: &Path) -> io::Result<()> {
        self.meta.remove(path).await
    }

    async fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.meta.rename(from, to).await
    }

    async fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        self.meta.sync_dir(dir).await
    }
}

impl UringFile {
    fn check_writable(&self) -> io::Result<()> {
        if self.poisoned.load(Ordering::Acquire) {
            Err(poisoned_error())
        } else {
            Ok(())
        }
    }

    async fn buf_op(&self, op: Op, len: usize) -> BufResult {
        match self.ring.submit(Arc::clone(&self.file), op).await {
            Ok(Done::Buf(buf, r)) => (buf, r),
            Ok(Done::Unit(r)) => (IoBuf::with_len(len), r),
            Err(e) => (IoBuf::with_len(len), Err(e)),
        }
    }
}

impl File for UringFile {
    async fn read_at(&self, buf: IoBuf, offset: u64) -> BufResult {
        if let Err(e) = check_aligned(offset, buf.len()) {
            return (buf, Err(e));
        }
        if buf.is_empty() {
            return (buf, Ok(()));
        }
        let len = buf.len();
        self.buf_op(Op::Read { buf, offset }, len).await
    }

    async fn write_at(&self, buf: IoBuf, offset: u64) -> BufResult {
        if let Err(e) = check_aligned(offset, buf.len()) {
            return (buf, Err(e));
        }
        if let Err(e) = self.check_writable() {
            return (buf, Err(e));
        }
        if buf.is_empty() {
            return (buf, Ok(()));
        }
        let len = buf.len();
        self.buf_op(Op::Write { buf, offset }, len).await
    }

    async fn sync_data(&self) -> io::Result<()> {
        self.check_writable()?;
        let result = match self.ring.submit(Arc::clone(&self.file), Op::SyncData).await {
            Ok(Done::Unit(r)) => r,
            Ok(Done::Buf(_, r)) => r,
            Err(e) => Err(e),
        };
        if result.is_err() {
            // The kernel may have dropped the dirty data; never let a later
            // flush report success for it.
            self.poisoned.store(true, Ordering::Release);
        }
        result
    }

    async fn set_len(&self, len: u64) -> io::Result<()> {
        check_aligned(len, 0)?;
        self.check_writable()?;
        let file = Arc::clone(&self.file);
        self.meta.pool.run(move || file.set_len(len)).await?
    }

    async fn size(&self) -> io::Result<u64> {
        let file = Arc::clone(&self.file);
        self.meta
            .pool
            .run(move || file.metadata().map(|m| m.len()))
            .await?
    }

    fn is_direct(&self) -> bool {
        self.direct
    }
}
