//! Runs the shared I/O suite against the io_uring backend (Linux).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;

use urdr_io::testsuite::Harness;
use urdr_io::{DirectIo, File, Fs, IoBuf, OpenOptions, UringFs};

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Drives a future on the current thread, parking while it waits for an
/// I/O worker.
fn block_on<T>(fut: impl Future<Output = T>) -> T {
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

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

/// A directory for tests: `URDR_IO_TEST_DIR` if set (CI points it at a real
/// disk so the direct I/O path is exercised), else the system temp dir.
fn test_root() -> PathBuf {
    std::env::var_os("URDR_IO_TEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn fresh_dir() -> PathBuf {
    let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = test_root().join(format!("urdr-io-uring-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct UringHarness {
    fs: UringFs,
    dirs: Vec<PathBuf>,
}

impl UringHarness {
    fn new() -> Self {
        Self {
            fs: UringFs::new(64).unwrap_or_else(|e| panic!("io_uring is unavailable: {e}")),
            dirs: Vec::new(),
        }
    }
}

impl Drop for UringHarness {
    fn drop(&mut self) {
        for d in &self.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

impl Harness for UringHarness {
    type Fs = UringFs;

    fn fs(&self) -> &UringFs {
        &self.fs
    }

    fn fresh_dir(&mut self) -> PathBuf {
        let d = fresh_dir();
        self.dirs.push(d.clone());
        d
    }
}

urdr_io::io_test_suite!(UringHarness::new(), block_on);

fn open(h: &mut UringHarness, direct: DirectIo) -> urdr_io::UringFile {
    let path = h.fresh_dir().join("data");
    block_on(h.fs.open(
        &path,
        OpenOptions {
            create: true,
            direct,
        },
    ))
    .unwrap()
}

#[test]
fn direct_io_through_the_ring() {
    let mut h = UringHarness::new();
    let f = open(&mut h, DirectIo::Require);
    assert!(f.is_direct());
    let mut buf = IoBuf::zeroed(4);
    buf.as_mut_slice().fill(0xC3);
    let (buf, r) = block_on(f.write_at(buf, 8192));
    r.unwrap();
    block_on(f.sync_data()).unwrap();
    let (back, r) = block_on(f.read_at(IoBuf::zeroed(4), 8192));
    r.unwrap();
    assert_eq!(back.as_slice(), buf.as_slice());
}

/// Many requests in flight at once, more than the ring has entries, all
/// complete with their own data.
#[test]
fn more_requests_than_ring_entries() {
    let mut h = UringHarness::new();
    let f = open(&mut h, DirectIo::Prefer);
    let n = 200u64;
    let writes: Vec<_> = (0..n)
        .map(|i| {
            let mut buf = IoBuf::zeroed(1);
            buf.as_mut_slice().fill(i as u8);
            f.write_at(buf, i * urdr_io::IO_ALIGN as u64)
        })
        .collect();
    for w in writes {
        block_on(w).1.unwrap();
    }
    let reads: Vec<_> = (0..n)
        .map(|i| f.read_at(IoBuf::zeroed(1), i * urdr_io::IO_ALIGN as u64))
        .collect();
    for (i, r) in reads.into_iter().enumerate() {
        let (buf, res) = block_on(r);
        res.unwrap();
        assert!(buf.as_slice().iter().all(|&b| b == i as u8), "block {i}");
    }
}

/// Dropping a future after its request was submitted must not free the
/// buffer under the kernel or hang the ring.
#[test]
fn dropped_request_is_harmless() {
    let mut h = UringHarness::new();
    let f = open(&mut h, DirectIo::Prefer);
    for i in 0..50u64 {
        let mut fut = Box::pin(f.write_at(IoBuf::zeroed(8), i * 8 * urdr_io::IO_ALIGN as u64));
        let waker = Waker::noop();
        let _ = fut.as_mut().poll(&mut Context::from_waker(waker));
        drop(fut);
    }
    // The ring still works afterwards.
    let (_, r) = block_on(f.write_at(IoBuf::zeroed(1), 0));
    r.unwrap();
    block_on(f.sync_data()).unwrap();
}
