//! Write-ahead log tests on the real file system through `PoolFs`, wrapped
//! to count and fail `sync_data` calls.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;

use urdr_io::{BufResult, File, Fs, IoBuf, OpenOptions, PoolFile, PoolFs};
use urdr_storage_api::Lsn;
use urdr_wal::format::{RECORD_HEADER_SIZE, SEGMENT_HEADER_SIZE, segment_name};
use urdr_wal::{RecordKind, Wal, WalConfig, WalError};

// ---------------------------------------------------------------------------
// A tiny executor.

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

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

/// Runs futures concurrently on the current thread.
async fn join_all<'a, T: Unpin>(futs: Vec<Pin<Box<dyn Future<Output = T> + 'a>>>) -> Vec<T> {
    struct JoinAll<'a, T> {
        futs: Vec<Option<Pin<Box<dyn Future<Output = T> + 'a>>>>,
        out: Vec<Option<T>>,
    }
    impl<T: Unpin> Future for JoinAll<'_, T> {
        type Output = Vec<T>;
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Vec<T>> {
            let this = self.get_mut();
            for (slot, out) in this.futs.iter_mut().zip(this.out.iter_mut()) {
                if let Some(f) = slot {
                    if let Poll::Ready(v) = f.as_mut().poll(cx) {
                        *out = Some(v);
                        *slot = None;
                    }
                }
            }
            if this.futs.iter().all(Option::is_none) {
                Poll::Ready(this.out.iter_mut().map(|o| o.take().unwrap()).collect())
            } else {
                Poll::Pending
            }
        }
    }
    let n = futs.len();
    JoinAll {
        futs: futs.into_iter().map(Some).collect(),
        out: (0..n).map(|_| None).collect(),
    }
    .await
}

// ---------------------------------------------------------------------------
// A file system that counts syncs and can fail the next one.

#[derive(Clone)]
struct TestFs {
    inner: PoolFs,
    syncs: Arc<AtomicUsize>,
    fail_next_sync: Arc<AtomicBool>,
}

impl TestFs {
    fn new() -> Self {
        Self {
            inner: PoolFs::new(4).unwrap(),
            syncs: Arc::new(AtomicUsize::new(0)),
            fail_next_sync: Arc::new(AtomicBool::new(false)),
        }
    }

    fn syncs(&self) -> usize {
        self.syncs.load(Ordering::SeqCst)
    }
}

struct TestFile {
    inner: PoolFile,
    syncs: Arc<AtomicUsize>,
    fail_next_sync: Arc<AtomicBool>,
}

impl Fs for TestFs {
    type File = TestFile;

    async fn open(&self, path: &Path, options: OpenOptions) -> io::Result<TestFile> {
        Ok(TestFile {
            inner: self.inner.open(path, options).await?,
            syncs: Arc::clone(&self.syncs),
            fail_next_sync: Arc::clone(&self.fail_next_sync),
        })
    }

    async fn remove(&self, path: &Path) -> io::Result<()> {
        self.inner.remove(path).await
    }

    async fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.inner.rename(from, to).await
    }

    async fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        self.inner.sync_dir(dir).await
    }
}

impl File for TestFile {
    async fn read_at(&self, buf: IoBuf, offset: u64) -> BufResult {
        self.inner.read_at(buf, offset).await
    }

    async fn write_at(&self, buf: IoBuf, offset: u64) -> BufResult {
        self.inner.write_at(buf, offset).await
    }

    async fn sync_data(&self) -> io::Result<()> {
        if self.fail_next_sync.swap(false, Ordering::SeqCst) {
            return Err(io::Error::other("injected sync failure"));
        }
        self.syncs.fetch_add(1, Ordering::SeqCst);
        self.inner.sync_data().await
    }

    async fn set_len(&self, len: u64) -> io::Result<()> {
        self.inner.set_len(len).await
    }

    async fn size(&self) -> io::Result<u64> {
        self.inner.size().await
    }

    fn is_direct(&self) -> bool {
        self.inner.is_direct()
    }
}

// ---------------------------------------------------------------------------
// Helpers.

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

/// A temporary directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::var_os("URDR_IO_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = root.join(format!("urdr-wal-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const DB: [u8; 16] = *b"urdr-wal-test-db";
const SMALL: WalConfig = WalConfig {
    segment_size: 64 * 1024,
};
const DATA: RecordKind = RecordKind::FIRST_USER;

fn body(i: u64, len: usize) -> Vec<u8> {
    (0..len).map(|j| (i as usize * 31 + j) as u8).collect()
}

/// Overwrites `bytes.len()` bytes of segment `index` at `offset`, bypassing
/// the log.
fn scribble(dir: &Path, index: u64, offset: u64, bytes: &[u8]) {
    use std::io::{Seek, SeekFrom, Write};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join(segment_name(index)))
        .unwrap();
    f.seek(SeekFrom::Start(offset)).unwrap();
    f.write_all(bytes).unwrap();
    f.sync_all().unwrap();
}

fn user_bodies(records: &[urdr_wal::Record]) -> Vec<Vec<u8>> {
    records
        .iter()
        .filter(|r| r.kind == DATA)
        .map(|r| r.body.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Tests.

#[test]
fn committed_records_survive_reopen() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        let a = wal.append(DATA, 7, Lsn::ZERO, b"first").unwrap();
        let b = wal.append(DATA, 7, a, b"second").unwrap();
        let c = wal.commit(7, b).await.unwrap();
        assert!(wal.durable_lsn() > c);
        wal.append(DATA, 8, Lsn::ZERO, b"never committed").unwrap();
        wal.flush_all().await.unwrap();
        drop(wal);

        let (wal, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(
            user_bodies(&rec.records),
            vec![
                b"first".to_vec(),
                b"second".to_vec(),
                b"never committed".to_vec()
            ]
        );
        assert_eq!(rec.records[1].prev_lsn, a);
        assert_eq!(rec.records[2].lsn, c);
        assert_eq!(rec.committed().into_iter().collect::<Vec<_>>(), vec![7]);
        assert_eq!(rec.end, wal.end_lsn());
        assert_eq!(rec.end, wal.durable_lsn());
    });
}

#[test]
fn unflushed_records_are_lost() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        wal.append(DATA, 1, Lsn::ZERO, b"durable").unwrap();
        wal.flush_all().await.unwrap();
        wal.append(DATA, 1, Lsn::ZERO, b"buffered only").unwrap();
        drop(wal);
        let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(user_bodies(&rec.records), vec![b"durable".to_vec()]);
    });
}

#[test]
fn records_continue_after_reopen_across_many_cycles() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    let mut expected = Vec::new();
    block_on(async {
        Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        for round in 0..20u64 {
            let (wal, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
            assert_eq!(user_bodies(&rec.records), expected, "round {round}");
            // Odd sizes so the tail block is partial at every reopen.
            for i in 0..5 {
                let b = body(round * 10 + i, (round * 37 + i * 13) as usize % 900);
                wal.append(DATA, round, Lsn::ZERO, &b).unwrap();
                expected.push(b);
            }
            wal.flush_all().await.unwrap();
        }
    });
}

#[test]
fn records_roll_over_into_new_segments() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        let mut expected = Vec::new();
        for i in 0..400u64 {
            let b = body(i, 700 + (i as usize % 300));
            wal.append(DATA, i, Lsn::ZERO, &b).unwrap();
            expected.push(b);
            if i % 17 == 0 {
                wal.flush_all().await.unwrap();
            }
        }
        wal.flush_all().await.unwrap();
        let segments = wal.end_lsn().0 / SMALL.segment_size;
        assert!(segments >= 3, "expected several segments, got {segments}");
        drop(wal);
        let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(user_bodies(&rec.records), expected);
    });
}

#[test]
fn records_that_end_exactly_at_a_segment_boundary() {
    // 30 frames of 2048 bytes fill a 64 KiB segment after its 4 KiB header.
    let body_len = 2048 - RECORD_HEADER_SIZE;
    for flush_at_boundary in [false, true] {
        let dir = TempDir::new();
        let fs = TestFs::new();
        block_on(async {
            let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
            let mut expected = Vec::new();
            for i in 0..30u64 {
                let b = body(i, body_len);
                wal.append(DATA, 1, Lsn::ZERO, &b).unwrap();
                expected.push(b);
            }
            assert_eq!(wal.end_lsn().0, SMALL.segment_size);
            if flush_at_boundary {
                wal.flush_all().await.unwrap();
            }
            let next = wal.append(DATA, 1, Lsn::ZERO, b"next").unwrap();
            assert_eq!(next.0, SMALL.segment_size + SEGMENT_HEADER_SIZE);
            expected.push(b"next".to_vec());
            wal.flush_all().await.unwrap();
            drop(wal);
            let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
            assert_eq!(user_bodies(&rec.records), expected);
        });
    }
}

#[test]
fn largest_record_fits_and_larger_is_refused() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        let max = SMALL.max_body();
        wal.append(DATA, 1, Lsn::ZERO, b"small").unwrap();
        wal.append(DATA, 1, Lsn::ZERO, &body(1, max)).unwrap();
        assert!(matches!(
            wal.append(DATA, 1, Lsn::ZERO, &body(2, max + 1)),
            Err(WalError::RecordTooLarge { .. })
        ));
        wal.flush_all().await.unwrap();
        drop(wal);
        let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(
            user_bodies(&rec.records),
            vec![b"small".to_vec(), body(1, max)]
        );
    });
}

#[test]
fn concurrent_commits_share_one_sync() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        let before = fs.syncs();
        let futs: Vec<Pin<Box<dyn Future<Output = urdr_wal::Result<Lsn>> + '_>>> = (0..50u64)
            .map(|t| {
                let wal = &wal;
                Box::pin(async move {
                    let a = wal.append(DATA, t, Lsn::ZERO, &body(t, 100))?;
                    wal.commit(t, a).await
                }) as Pin<Box<dyn Future<Output = _>>>
            })
            .collect();
        let results = join_all(futs).await;
        assert!(results.iter().all(Result::is_ok));
        let syncs = fs.syncs() - before;
        // The first commit flushes alone; every other commit joins the one
        // flush that follows it.
        assert!(syncs <= 2, "50 commits took {syncs} syncs");
        drop(wal);
        let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(rec.committed().len(), 50);
    });
}

#[test]
fn failed_sync_poisons_the_log_and_reopen_recovers() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        let a = wal.append(DATA, 1, Lsn::ZERO, b"safe").unwrap();
        wal.commit(1, a).await.unwrap();
        wal.append(DATA, 2, Lsn::ZERO, b"doomed").unwrap();
        fs.fail_next_sync.store(true, Ordering::SeqCst);
        assert!(matches!(wal.flush_all().await, Err(WalError::Io(_))));
        assert!(matches!(
            wal.append(DATA, 3, Lsn::ZERO, b"x"),
            Err(WalError::Poisoned)
        ));
        assert!(matches!(wal.flush_all().await, Err(WalError::Poisoned)));
        drop(wal);
        let (wal, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        // "doomed" was written but its sync failed: it may or may not be on
        // disk. "safe" must be.
        assert_eq!(user_bodies(&rec.records)[0], b"safe".to_vec());
        assert!(rec.committed().contains(&1));
        let b = wal.append(DATA, 4, Lsn::ZERO, b"after").unwrap();
        wal.commit(4, b).await.unwrap();
    });
}

#[test]
fn torn_tail_is_discarded_and_stale_bytes_are_ignored() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        wal.append(DATA, 1, Lsn::ZERO, b"kept").unwrap();
        wal.flush_all().await.unwrap();
        // One flush holds both records, so neither proves the other durable.
        let torn = wal.append(DATA, 1, Lsn::ZERO, &body(1, 64)).unwrap();
        wal.append(DATA, 1, Lsn::ZERO, &body(2, 64)).unwrap();
        wal.flush_all().await.unwrap();
        drop(wal);

        // Damage the first record of the last flush: a torn write.
        scribble(&dir.0, 0, torn.0 + RECORD_HEADER_SIZE as u64, &[0xff; 8]);
        let (wal, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(user_bodies(&rec.records), vec![b"kept".to_vec()]);
        assert_eq!(rec.end, torn);

        // New records overwrite the torn one. The old second record, still
        // on disk beyond them, belongs to an older epoch and is ignored.
        wal.append(DATA, 2, Lsn::ZERO, &body(3, 64)).unwrap();
        wal.flush_all().await.unwrap();
        drop(wal);
        let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(
            user_bodies(&rec.records),
            vec![b"kept".to_vec(), body(3, 64)]
        );
    });
}

#[test]
fn damage_before_later_durable_records_is_mid_log_corruption() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        let early = wal.append(DATA, 1, Lsn::ZERO, b"early").unwrap();
        wal.flush_all().await.unwrap();
        let later = wal.append(DATA, 1, Lsn::ZERO, b"later").unwrap();
        wal.flush_all().await.unwrap();
        drop(wal);

        scribble(&dir.0, 0, early.0 + RECORD_HEADER_SIZE as u64, b"EARLY");
        match Wal::open(fs.clone(), &dir.0, DB).await {
            Err(WalError::MidLogCorruption { at, later: l }) => {
                assert_eq!(at, early);
                assert_eq!(l, later);
            }
            other => panic!("expected mid-log corruption, got {other:?}"),
        }
    });
}

#[test]
fn damage_detected_by_a_record_in_a_later_segment() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        let first = wal.append(DATA, 1, Lsn::ZERO, &body(0, 2000)).unwrap();
        wal.flush_all().await.unwrap();
        while wal.end_lsn().0 < SMALL.segment_size + SEGMENT_HEADER_SIZE + 4096 {
            wal.append(DATA, 1, Lsn::ZERO, &body(1, 2000)).unwrap();
            wal.flush_all().await.unwrap();
        }
        drop(wal);
        // Damage segment 0 from the second record's body to its end, so
        // only the records in segment 1 can prove the damage is mid-log.
        let from = first.0 + 2048 + RECORD_HEADER_SIZE as u64;
        let len = (SMALL.segment_size - from) as usize;
        scribble(&dir.0, 0, from, &vec![0xaa; len]);
        let r = Wal::open(fs.clone(), &dir.0, DB).await.map(|(_, r)| r.end);
        assert!(matches!(r, Err(WalError::MidLogCorruption { .. })), "{r:?}");
    });
}

#[test]
fn checkpoint_sets_redo_start_and_truncate_removes_old_segments() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        for i in 0..200u64 {
            wal.append(DATA, i, Lsn::ZERO, &body(i, 1000)).unwrap();
        }
        let redo = wal.append(DATA, 999, Lsn::ZERO, b"redo from here").unwrap();
        wal.append(DATA, 1000, Lsn::ZERO, b"after").unwrap();
        wal.checkpoint(redo).await.unwrap();
        let keep = redo.0 / SMALL.segment_size;
        assert!(keep >= 2);
        wal.truncate_before(redo).await.unwrap();
        for index in 0..keep {
            assert!(!dir.0.join(segment_name(index)).exists(), "segment {index}");
        }
        assert!(dir.0.join(segment_name(keep)).exists());
        drop(wal);

        let (wal, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(rec.redo_start, redo);
        assert_eq!(
            user_bodies(&rec.records),
            vec![b"redo from here".to_vec(), b"after".to_vec()]
        );
        assert_eq!(rec.records.last().unwrap().kind, RecordKind::CHECKPOINT);
        wal.append(DATA, 1, Lsn::ZERO, b"more").unwrap();
        wal.flush_all().await.unwrap();
        drop(wal);
        let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(user_bodies(&rec.records).last().unwrap(), b"more");
    });
}

#[test]
fn file_names_list_the_log_and_remove_files_deletes_all_of_it() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        assert!(Wal::file_names(&fs, &dir.0).await.unwrap().is_empty());
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        for i in 0..200u64 {
            wal.append(DATA, i, Lsn::ZERO, &body(i, 1000)).unwrap();
        }
        let redo = wal.append(DATA, 999, Lsn::ZERO, b"redo from here").unwrap();
        wal.checkpoint(redo).await.unwrap();
        wal.truncate_before(redo).await.unwrap();
        let keep = redo.0 / SMALL.segment_size;
        let last = wal.end_lsn().0 / SMALL.segment_size;
        drop(wal);
        let names = Wal::file_names(&fs, &dir.0).await.unwrap();
        let mut want = vec!["wal.ctl".to_owned()];
        want.extend((keep..=last).map(segment_name));
        assert_eq!(names, want);
        // A segment a crash left before the first one goes too.
        std::fs::write(dir.0.join(segment_name(0)), b"left over").unwrap();
        Wal::remove_files(&fs, &dir.0).await.unwrap();
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
        // Again, with nothing left, is fine.
        Wal::remove_files(&fs, &dir.0).await.unwrap();
    });
}

#[test]
fn half_created_segment_is_initialised_again() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        let wal = Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        wal.append(DATA, 1, Lsn::ZERO, b"one").unwrap();
        wal.flush_all().await.unwrap();
        drop(wal);
        // A crash while creating segment 1 left an empty file behind.
        std::fs::write(dir.0.join(segment_name(1)), b"").unwrap();

        let (wal, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(user_bodies(&rec.records), vec![b"one".to_vec()]);
        let mut expected = vec![b"one".to_vec()];
        while wal.end_lsn().0 < SMALL.segment_size + SEGMENT_HEADER_SIZE + 4096 {
            let b = body(expected.len() as u64, 3000);
            wal.append(DATA, 1, Lsn::ZERO, &b).unwrap();
            expected.push(b);
        }
        wal.flush_all().await.unwrap();
        drop(wal);
        let (_, rec) = Wal::open(fs.clone(), &dir.0, DB).await.unwrap();
        assert_eq!(user_bodies(&rec.records), expected);
    });
}

#[test]
fn wrong_database_and_bad_config_are_errors() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        Wal::create(fs.clone(), &dir.0, DB, SMALL).await.unwrap();
        assert!(matches!(
            Wal::open(fs.clone(), &dir.0, [9; 16]).await,
            Err(WalError::WrongDatabase)
        ));
        let other = TempDir::new();
        for segment_size in [4096, 64 * 1024 + 1] {
            assert!(matches!(
                Wal::create(fs.clone(), &other.0, DB, WalConfig { segment_size }).await,
                Err(WalError::InvalidConfig(_))
            ));
        }
        let empty = TempDir::new();
        assert!(matches!(
            Wal::open(fs.clone(), &empty.0, DB).await,
            Err(WalError::Io(_))
        ));
    });
}

/// A log over four segments, one commit per flush, and what a healthy open
/// recovers from it.
async fn four_segments(fs: &TestFs, dir: &Path) -> usize {
    let wal = Wal::create(fs.clone(), dir, DB, SMALL).await.unwrap();
    let mut txn = 0;
    while wal.end_lsn().0 < 3 * SMALL.segment_size + SEGMENT_HEADER_SIZE + 4096 {
        txn += 1;
        let a = wal.append(DATA, txn, Lsn::ZERO, &body(txn, 1000)).unwrap();
        wal.commit(txn, a).await.unwrap();
    }
    drop(wal);
    let (_, rec) = Wal::open(fs.clone(), dir, DB).await.unwrap();
    assert_eq!(rec.committed().len() as u64, txn);
    txn as usize
}

/// Damage to a segment's header, or to the file as a whole, used to pass
/// for the end of the log and dropped every commit after it in silence.
#[test]
fn an_unreadable_segment_with_later_records_is_mid_log_corruption() {
    type Damage = fn(&Path, u64);
    let cases: [(&str, Damage); 4] = [
        ("header", |dir, index| scribble(dir, index, 0, &[0xff; 16])),
        ("whole segment", |dir, index| {
            scribble(dir, index, 0, &vec![0; SMALL.segment_size as usize]);
        }),
        ("cut short", |dir, index| {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join(segment_name(index)))
                .unwrap();
            f.set_len(SMALL.segment_size / 2).unwrap();
        }),
        ("missing", |dir, index| {
            std::fs::remove_file(dir.join(segment_name(index))).unwrap();
        }),
    ];
    for (what, damage) in cases {
        for index in 0..3 {
            let dir = TempDir::new();
            let fs = TestFs::new();
            block_on(async {
                four_segments(&fs, &dir.0).await;
                damage(&dir.0, index);
                let start = Lsn(index * SMALL.segment_size + SEGMENT_HEADER_SIZE);
                match Wal::open(fs.clone(), &dir.0, DB).await {
                    Err(WalError::MidLogCorruption { at, later }) => {
                        assert_eq!(at, start, "{what} of segment {index}");
                        assert!(later >= start);
                    }
                    other => panic!("{what} of segment {index}: got {other:?}"),
                }
            });
        }
    }
}

/// The last segment has nothing after it, so its own records are the proof.
#[test]
fn a_damaged_header_of_the_last_segment_is_mid_log_corruption() {
    let dir = TempDir::new();
    let fs = TestFs::new();
    block_on(async {
        four_segments(&fs, &dir.0).await;
        scribble(&dir.0, 3, 0, &[0xff; 16]);
        let r = Wal::open(fs.clone(), &dir.0, DB).await.map(|(_, r)| r.end);
        assert!(matches!(r, Err(WalError::MidLogCorruption { .. })), "{r:?}");
    });
}
