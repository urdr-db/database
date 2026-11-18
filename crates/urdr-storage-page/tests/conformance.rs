//! Runs the shared backend conformance suite against `PageStore`, on the
//! simulated disk and on the real file system.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::future::Future;
use std::path::{Path, PathBuf};

use urdr_storage_api::{PAGE_SIZE, PageId};
use urdr_storage_mem::conformance::Harness;
use urdr_storage_page::PageStore;

const DB: [u8; 16] = *b"page-store-test!";

/// Flips `bit` of `bytes`.
fn flip(bytes: &mut [u8], bit: usize) {
    bytes[bit / 8] ^= 1 << (bit % 8);
}

mod sim {
    use std::cell::RefCell;

    use urdr_sim::{FaultConfig, Sim, SimFs};

    use super::*;

    const PATH: &str = "/db/data.urdr";

    thread_local! {
        static SIM: RefCell<Option<Sim>> = const { RefCell::new(None) };
    }

    pub struct SimHarness {
        fs: SimFs,
    }

    impl SimHarness {
        pub fn new() -> Self {
            let sim = Sim::with_faults(0x5EED, FaultConfig::none());
            let fs = sim.fs();
            SIM.with(|s| *s.borrow_mut() = Some(sim));
            Self { fs }
        }
    }

    impl Harness for SimHarness {
        type Backend = PageStore<SimFs>;

        async fn create(&mut self) -> PageStore<SimFs> {
            PageStore::create(&self.fs, Path::new(PATH), DB)
                .await
                .unwrap()
        }

        async fn reopen(&mut self, backend: PageStore<SimFs>) -> PageStore<SimFs> {
            drop(backend);
            PageStore::open(&self.fs, Path::new(PATH)).await.unwrap()
        }

        async fn corrupt(&mut self, _: &PageStore<SimFs>, id: PageId, bit: usize) {
            let disk = self.fs.disk();
            let off = id.0 * PAGE_SIZE as u64;
            let mut page = disk.read(PATH, off, PAGE_SIZE).await.unwrap();
            flip(&mut page, bit);
            disk.write(PATH, off, &page).await.unwrap();
            disk.sync(PATH).await.unwrap();
        }
    }

    pub fn run(fut: impl Future<Output = ()>) {
        let handle = SIM.with(|s| s.borrow().as_ref().unwrap().handle());
        handle.block_on(fut).unwrap();
    }

    urdr_storage_mem::backend_conformance_tests!(SimHarness::new(), run);
}

mod pool {
    use std::pin::pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::task::{Context, Wake, Waker};
    use std::thread::Thread;

    use urdr_io::PoolFs;

    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    pub struct PoolHarness {
        fs: PoolFs,
        dir: PathBuf,
    }

    impl PoolHarness {
        pub fn new() -> Self {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::var_os("URDR_IO_TEST_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            let dir = root.join(format!("urdr-page-test-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self {
                fs: PoolFs::new(2).unwrap(),
                dir,
            }
        }

        fn path(&self) -> PathBuf {
            self.dir.join("data.urdr")
        }
    }

    impl Drop for PoolHarness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Harness for PoolHarness {
        type Backend = PageStore<PoolFs>;

        async fn create(&mut self) -> PageStore<PoolFs> {
            PageStore::create(&self.fs, &self.path(), DB).await.unwrap()
        }

        async fn reopen(&mut self, backend: PageStore<PoolFs>) -> PageStore<PoolFs> {
            drop(backend);
            PageStore::open(&self.fs, &self.path()).await.unwrap()
        }

        async fn corrupt(&mut self, _: &PageStore<PoolFs>, id: PageId, bit: usize) {
            use std::io::{Read, Seek, SeekFrom, Write};
            let mut f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(self.path())
                .unwrap();
            let off = id.0 * PAGE_SIZE as u64;
            let mut page = vec![0u8; PAGE_SIZE];
            f.seek(SeekFrom::Start(off)).unwrap();
            f.read_exact(&mut page).unwrap();
            flip(&mut page, bit);
            f.seek(SeekFrom::Start(off)).unwrap();
            f.write_all(&page).unwrap();
            f.sync_all().unwrap();
        }
    }

    struct ThreadWaker(Thread);

    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    pub fn run(fut: impl Future<Output = ()>) {
        let mut fut = pin!(fut);
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        while fut.as_mut().poll(&mut cx).is_pending() {
            std::thread::park();
        }
    }

    urdr_storage_mem::backend_conformance_tests!(PoolHarness::new(), run);
}
