//! Runs the shared I/O suite against the thread-pool backend on the real
//! file system, plus pool-specific checks.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;

use urdr_io::testsuite::Harness;
use urdr_io::{DirectIo, File, Fs, IoBuf, OpenOptions, PoolFs};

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
    let dir = test_root().join(format!("urdr-io-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct PoolHarness {
    fs: PoolFs,
    dirs: Vec<PathBuf>,
}

impl PoolHarness {
    fn new() -> Self {
        Self {
            fs: PoolFs::new(4).unwrap(),
            dirs: Vec::new(),
        }
    }
}

impl Drop for PoolHarness {
    fn drop(&mut self) {
        for d in &self.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

impl Harness for PoolHarness {
    type Fs = PoolFs;

    fn fs(&self) -> &PoolFs {
        &self.fs
    }

    fn fresh_dir(&mut self) -> PathBuf {
        let d = fresh_dir();
        self.dirs.push(d.clone());
        d
    }
}

urdr_io::io_test_suite!(PoolHarness::new(), block_on);

#[test]
fn buffered_open_is_not_direct() {
    let mut h = PoolHarness::new();
    let path = h.fresh_dir().join("data");
    let f = block_on(h.fs.open(
        &path,
        OpenOptions {
            create: true,
            direct: DirectIo::Off,
        },
    ))
    .unwrap();
    assert!(!f.is_direct());
}

/// Direct I/O must work in the test directory. Every CI runner's temp
/// directory is on a real disk, so this checks the direct path on all
/// three platforms. On a file system without direct I/O (such as tmpfs),
/// set `URDR_IO_TEST_DIR` to a directory on a real disk.
#[test]
fn direct_io_works_in_test_dir() {
    let mut h = PoolHarness::new();
    let path = h.fresh_dir().join("data");
    let f = block_on(h.fs.open(
        &path,
        OpenOptions {
            create: true,
            direct: DirectIo::Require,
        },
    ))
    .unwrap_or_else(|e| {
        panic!(
            "direct I/O failed in {}: {e}; set URDR_IO_TEST_DIR to a real disk",
            path.display()
        )
    });
    assert!(f.is_direct());
    let mut buf = IoBuf::zeroed(2);
    buf.as_mut_slice().fill(0x5A);
    let (buf, r) = block_on(f.write_at(buf, 0));
    r.unwrap();
    block_on(f.sync_data()).unwrap();
    let (back, r) = block_on(f.read_at(IoBuf::zeroed(2), 0));
    r.unwrap();
    assert_eq!(back.as_slice(), buf.as_slice());
}

#[test]
fn io_buf_is_aligned() {
    for blocks in [0, 1, 3] {
        let buf = IoBuf::zeroed(blocks);
        assert_eq!(buf.len(), blocks * urdr_io::IO_ALIGN);
        assert_eq!(buf.as_slice().as_ptr() as usize % urdr_io::IO_ALIGN, 0);
    }
    assert_eq!(IoBuf::with_len(1).len(), urdr_io::IO_ALIGN);
    assert_eq!(IoBuf::with_len(4097).len(), 2 * urdr_io::IO_ALIGN);
}

#[test]
fn concurrent_requests_complete() {
    let mut h = PoolHarness::new();
    let path = h.fresh_dir().join("data");
    let f = block_on(h.fs.open(
        &path,
        OpenOptions {
            create: true,
            direct: DirectIo::Prefer,
        },
    ))
    .unwrap();
    // Start many writes before awaiting any, so workers run them in parallel.
    let futs: Vec<_> = (0..32u64)
        .map(|i| {
            let mut buf = IoBuf::zeroed(1);
            buf.as_mut_slice().fill(i as u8);
            f.write_at(buf, i * urdr_io::IO_ALIGN as u64)
        })
        .collect();
    for fut in futs {
        block_on(fut).1.unwrap();
    }
    for i in 0..32u64 {
        let (buf, r) = block_on(f.read_at(IoBuf::zeroed(1), i * urdr_io::IO_ALIGN as u64));
        r.unwrap();
        assert!(buf.as_slice().iter().all(|&b| b == i as u8));
    }
}
