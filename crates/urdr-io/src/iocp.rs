//! The I/O completion port backend (Windows).
//!
//! Files are opened with `FILE_FLAG_OVERLAPPED` and associated with one
//! completion port per [`IocpFs`]. Reads and writes are issued as overlapped
//! `ReadFile`/`WriteFile` calls; a dedicated completion thread waits on the
//! port and finishes each request. Opening, renaming, removing, flushing
//! (`FlushFileBuffers` has no overlapped form), `set_len` and `size` run on a
//! small thread pool.
//!
//! Each request lives in a heap allocation that starts with its
//! `OVERLAPPED`. The allocation owns the buffer and an `Arc` to the file and
//! is handed to the kernel as a raw pointer; only the completion thread turns
//! it back into a `Box`. The kernel therefore never writes into freed memory
//! or a closed handle, even if the caller's future is dropped.

use std::fs;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{
    ERROR_HANDLE_EOF, ERROR_IO_PENDING, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED, PostQueuedCompletionStatus,
};

use crate::file::{BufResult, DirectIo, File, Fs, OpenOptions, check_aligned, poisoned_error};
use crate::pool::PoolFs;
use crate::{IoBuf, oneshot};

const WAIT_FOREVER: u32 = u32::MAX;
/// Completion key posted to ask the completion thread to stop.
const SHUTDOWN_KEY: usize = usize::MAX;
/// Completion key used for every file association.
const FILE_KEY: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Write,
}

/// One overlapped request. `overlapped` must stay the first field: the
/// completion thread recovers the request from the `OVERLAPPED` pointer.
#[repr(C)]
struct Request {
    overlapped: OVERLAPPED,
    kind: Kind,
    buf: IoBuf,
    offset: u64,
    progress: usize,
    file: Arc<fs::File>,
    done: oneshot::Sender<(IoBuf, io::Result<()>)>,
}

struct Port {
    handle: OwnedHandle,
    in_flight: Arc<AtomicUsize>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

fn raw(h: &impl AsRawHandle) -> HANDLE {
    h.as_raw_handle() as HANDLE
}

impl Port {
    fn start() -> io::Result<Arc<Self>> {
        // SAFETY: creating a new port takes no pointers; the result is
        // checked before use.
        let h = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `h` is a new handle nothing else owns; `OwnedHandle`
        // closes it exactly once on drop.
        let handle = unsafe { OwnedHandle::from_raw_handle(h as _) };
        let thread_handle = handle.try_clone()?;
        let in_flight = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&in_flight);
        let thread = std::thread::Builder::new()
            .name("urdr-io-iocp".into())
            .spawn(move || completion_thread(thread_handle, counter))?;
        Ok(Arc::new(Self {
            handle,
            in_flight,
            thread: Mutex::new(Some(thread)),
        }))
    }

    fn associate(&self, file: &fs::File) -> io::Result<()> {
        // SAFETY: both handles are valid and open for the duration of the
        // call; association takes no pointers.
        let r = unsafe { CreateIoCompletionPort(raw(file), raw(&self.handle), FILE_KEY, 0) };
        if r.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        // SAFETY: posting a completion with a null OVERLAPPED takes no
        // pointers the kernel keeps.
        unsafe {
            PostQueuedCompletionStatus(raw(&self.handle), 0, SHUTDOWN_KEY, std::ptr::null());
        }
        if let Some(t) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
    }
}

/// Issues (or reissues) the remaining part of `req`. On success the kernel
/// owns the request until its completion arrives; on failure it is
/// returned so the caller can finish it.
fn issue(mut req: Box<Request>, in_flight: &AtomicUsize) -> Result<(), (Box<Request>, io::Error)> {
    let pos = req.offset + req.progress as u64;
    req.overlapped = OVERLAPPED::default();
    req.overlapped.Anonymous.Anonymous.Offset = pos as u32;
    req.overlapped.Anonymous.Anonymous.OffsetHigh = (pos >> 32) as u32;
    let handle = raw(&*req.file);
    let progress = req.progress;
    let len = (req.buf.len() - progress) as u32;
    let kind = req.kind;
    let ptr = Box::into_raw(req);
    in_flight.fetch_add(1, Ordering::AcqRel);
    // SAFETY: `ptr` came from `Box::into_raw` and is not touched again by
    // this thread unless the call fails synchronously. The buffer range
    // `[progress, len)` lies inside the request's own `IoBuf`, and the file
    // handle is kept open by the request's `Arc`. Both live in the leaked
    // box until the completion thread reclaims it, so they outlive the
    // kernel's use.
    let ok = unsafe {
        let overlapped = std::ptr::addr_of_mut!((*ptr).overlapped);
        match kind {
            Kind::Read => {
                let data = (*ptr).buf.as_mut_slice()[progress..].as_mut_ptr();
                ReadFile(handle, data, len, std::ptr::null_mut(), overlapped)
            }
            Kind::Write => {
                let data = (*ptr).buf.as_slice()[progress..].as_ptr();
                WriteFile(handle, data, len, std::ptr::null_mut(), overlapped)
            }
        }
    };
    if ok != 0 {
        return Ok(()); // completed at once; the port still gets a packet
    }
    // SAFETY: plain call reading the calling thread's last error.
    let err = unsafe { GetLastError() };
    if err == ERROR_IO_PENDING {
        return Ok(());
    }
    in_flight.fetch_sub(1, Ordering::AcqRel);
    // SAFETY: the call failed synchronously, so no completion packet will
    // be queued and the kernel holds no reference; we own `ptr` again.
    let req = unsafe { Box::from_raw(ptr) };
    Err((req, os_error(err)))
}

fn os_error(code: u32) -> io::Error {
    if code == ERROR_HANDLE_EOF {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "read past the end of the file",
        )
    } else {
        io::Error::from_raw_os_error(code as i32)
    }
}

fn finish(req: Request, result: io::Result<()>) {
    let Request { buf, done, .. } = req;
    done.send((buf, result));
}

fn completion_thread(port: OwnedHandle, in_flight: Arc<AtomicUsize>) {
    let mut stopping = false;
    loop {
        if stopping && in_flight.load(Ordering::Acquire) == 0 {
            return;
        }
        let mut bytes: u32 = 0;
        let mut key: usize = 0;
        let mut overlapped: *mut OVERLAPPED = std::ptr::null_mut();
        // SAFETY: all out-pointers point at locals that outlive the call.
        let ok = unsafe {
            GetQueuedCompletionStatus(
                raw(&port),
                &mut bytes,
                &mut key,
                &mut overlapped,
                WAIT_FOREVER,
            )
        };
        if overlapped.is_null() {
            if key == SHUTDOWN_KEY {
                stopping = true;
                continue;
            }
            if ok == 0 {
                // The port itself failed; nothing more will complete.
                return;
            }
            continue;
        }
        in_flight.fetch_sub(1, Ordering::AcqRel);
        // SAFETY: every non-null OVERLAPPED queued on this port is the
        // first field of a `Request` leaked by `issue`, and each is
        // dequeued exactly once, so reclaiming the box here is the only
        // owner.
        let mut req = unsafe { Box::from_raw(overlapped.cast::<Request>()) };
        if ok == 0 {
            // SAFETY: reads this thread's last error.
            let err = unsafe { GetLastError() };
            finish(*req, Err(os_error(err)));
            continue;
        }
        if bytes == 0 {
            let err = match req.kind {
                Kind::Read => os_error(ERROR_HANDLE_EOF),
                Kind::Write => io::Error::new(io::ErrorKind::WriteZero, "wrote zero bytes"),
            };
            finish(*req, Err(err));
            continue;
        }
        req.progress += bytes as usize;
        if req.progress >= req.buf.len() {
            finish(*req, Ok(()));
        } else if let Err((req, e)) = issue(req, &in_flight) {
            finish(*req, Err(e));
        }
    }
}

/// A file system whose reads and writes go through an I/O completion port.
#[derive(Clone)]
pub struct IocpFs {
    port: Arc<Port>,
    meta: PoolFs,
}

impl std::fmt::Debug for IocpFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IocpFs").finish_non_exhaustive()
    }
}

impl IocpFs {
    /// Creates a completion port and its completion thread.
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            port: Port::start()?,
            meta: PoolFs::new(1)?,
        })
    }
}

/// A file opened through [`IocpFs`].
pub struct IocpFile {
    file: Arc<fs::File>,
    direct: bool,
    poisoned: Arc<AtomicBool>,
    port: Arc<Port>,
    meta: PoolFs,
}

impl std::fmt::Debug for IocpFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IocpFile")
            .field("direct", &self.direct)
            .finish_non_exhaustive()
    }
}

fn open_overlapped(path: &Path, options: OpenOptions) -> io::Result<(fs::File, bool)> {
    let attempt = |direct: bool| {
        let mut o = fs::OpenOptions::new();
        o.read(true).write(true).create(options.create);
        let mut flags = FILE_FLAG_OVERLAPPED;
        // No FILE_FLAG_WRITE_THROUGH: like O_DIRECT on Linux, a write
        // bypasses the cache but is durable only after `sync_data`.
        // Write-through would wait for the disk on every page write.
        if direct {
            flags |= FILE_FLAG_NO_BUFFERING;
        }
        o.custom_flags(flags);
        o.open(path)
    };
    match options.direct {
        DirectIo::Off => Ok((attempt(false)?, false)),
        DirectIo::Require => Ok((attempt(true)?, true)),
        DirectIo::Prefer => match attempt(true) {
            Ok(f) => Ok((f, true)),
            Err(e)
                if e.kind() == io::ErrorKind::InvalidInput
                    || e.kind() == io::ErrorKind::Unsupported =>
            {
                Ok((attempt(false)?, false))
            }
            Err(e) => Err(e),
        },
    }
}

impl Fs for IocpFs {
    type File = IocpFile;

    async fn open(&self, path: &Path, options: OpenOptions) -> io::Result<IocpFile> {
        let p: PathBuf = path.to_path_buf();
        let (file, direct) = self
            .meta
            .pool
            .run(move || open_overlapped(&p, options))
            .await??;
        self.port.associate(&file)?;
        Ok(IocpFile {
            file: Arc::new(file),
            direct,
            poisoned: Arc::new(AtomicBool::new(false)),
            port: Arc::clone(&self.port),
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

impl IocpFile {
    fn check_writable(&self) -> io::Result<()> {
        if self.poisoned.load(Ordering::Acquire) {
            Err(poisoned_error())
        } else {
            Ok(())
        }
    }

    async fn submit(&self, kind: Kind, buf: IoBuf, offset: u64) -> BufResult {
        let len = buf.len();
        let (tx, rx) = oneshot::channel();
        let req = Box::new(Request {
            overlapped: OVERLAPPED::default(),
            kind,
            buf,
            offset,
            progress: 0,
            file: Arc::clone(&self.file),
            done: tx,
        });
        if let Err((req, e)) = issue(req, &self.port.in_flight) {
            let Request { buf, .. } = *req;
            return (buf, Err(e));
        }
        match rx.await {
            Some(done) => done,
            None => (
                IoBuf::with_len(len),
                Err(io::Error::other("completion thread dropped a request")),
            ),
        }
    }
}

impl File for IocpFile {
    async fn read_at(&self, buf: IoBuf, offset: u64) -> BufResult {
        if let Err(e) = check_aligned(offset, buf.len()) {
            return (buf, Err(e));
        }
        if buf.is_empty() {
            return (buf, Ok(()));
        }
        self.submit(Kind::Read, buf, offset).await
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
        self.submit(Kind::Write, buf, offset).await
    }

    async fn sync_data(&self) -> io::Result<()> {
        self.check_writable()?;
        let file = Arc::clone(&self.file);
        let poisoned = Arc::clone(&self.poisoned);
        let result = self
            .meta
            .pool
            .run(move || {
                let r = file.sync_data();
                if r.is_err() {
                    poisoned.store(true, Ordering::Release);
                }
                r
            })
            .await;
        match result {
            Ok(r) => r,
            Err(e) => {
                self.poisoned.store(true, Ordering::Release);
                Err(e)
            }
        }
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
