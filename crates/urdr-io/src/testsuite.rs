//! The shared I/O test suite every [`Fs`] implementation must pass: the
//! thread-pool backend here, the io_uring and IOCP backends, and the
//! simulated disk in `urdr-sim`.
//!
//! A backend plugs in through [`Harness`]; [`io_test_suite!`] turns each
//! case into its own `#[test]`. This module is test support: its cases
//! panic when a backend breaks the contract.

use std::future::Future;
use std::io::ErrorKind;
use std::path::PathBuf;

use crate::{DirectIo, File, Fs, IO_ALIGN, IoBuf, OpenOptions};

/// Connects a file system to the suite.
pub trait Harness {
    /// The file system under test.
    type Fs: Fs;

    /// The file system.
    fn fs(&self) -> &Self::Fs;

    /// A fresh, empty directory that exists, for one test case.
    fn fresh_dir(&mut self) -> PathBuf;
}

fn create() -> OpenOptions {
    OpenOptions {
        create: true,
        direct: DirectIo::Prefer,
    }
}

fn existing() -> OpenOptions {
    OpenOptions {
        create: false,
        direct: DirectIo::Prefer,
    }
}

fn pattern(blocks: usize, seed: u8) -> IoBuf {
    let mut buf = IoBuf::zeroed(blocks);
    for (i, b) in buf.as_mut_slice().iter_mut().enumerate() {
        *b = seed.wrapping_add((i % 251) as u8);
    }
    buf
}

async fn must<T>(fut: impl Future<Output = std::io::Result<T>>, what: &str) -> T {
    match fut.await {
        Ok(v) => v,
        Err(e) => panic!("{what}: {e}"),
    }
}

async fn write<F: File>(f: &F, buf: IoBuf, offset: u64, what: &str) -> IoBuf {
    let (buf, r) = f.write_at(buf, offset).await;
    if let Err(e) = r {
        panic!("{what}: {e}");
    }
    buf
}

async fn read<F: File>(f: &F, blocks: usize, offset: u64, what: &str) -> IoBuf {
    let (buf, r) = f.read_at(IoBuf::zeroed(blocks), offset).await;
    if let Err(e) = r {
        panic!("{what}: {e}");
    }
    buf
}

/// Data written at several offsets reads back byte for byte.
pub async fn write_then_read<H: Harness>(h: &mut H) {
    let path = h.fresh_dir().join("data");
    let f = must(h.fs().open(&path, create()), "open").await;
    let a = write(&f, pattern(2, 1), 0, "write a").await;
    let b = write(&f, pattern(1, 9), 5 * IO_ALIGN as u64, "write b").await;
    assert_eq!(read(&f, 2, 0, "read a").await.as_slice(), a.as_slice());
    assert_eq!(
        read(&f, 1, 5 * IO_ALIGN as u64, "read b").await.as_slice(),
        b.as_slice()
    );
    // The gap between the writes reads as zeros.
    let gap = read(&f, 3, 2 * IO_ALIGN as u64, "read gap").await;
    assert!(gap.as_slice().iter().all(|&x| x == 0), "gap is not zero");
    assert_eq!(must(f.size(), "size").await, 6 * IO_ALIGN as u64);
}

/// Overwriting part of a file changes only that part.
pub async fn overwrite_in_place<H: Harness>(h: &mut H) {
    let path = h.fresh_dir().join("data");
    let f = must(h.fs().open(&path, create()), "open").await;
    let first = write(&f, pattern(3, 1), 0, "write").await;
    let middle = write(&f, pattern(1, 77), IO_ALIGN as u64, "overwrite").await;
    let all = read(&f, 3, 0, "read").await;
    let s = all.as_slice();
    assert_eq!(&s[..IO_ALIGN], &first.as_slice()[..IO_ALIGN]);
    assert_eq!(&s[IO_ALIGN..2 * IO_ALIGN], middle.as_slice());
    assert_eq!(&s[2 * IO_ALIGN..], &first.as_slice()[2 * IO_ALIGN..]);
}

/// Reading past the end fails with `UnexpectedEof` and returns the buffer.
pub async fn read_past_end_fails<H: Harness>(h: &mut H) {
    let path = h.fresh_dir().join("data");
    let f = must(h.fs().open(&path, create()), "open").await;
    write(&f, pattern(1, 3), 0, "write").await;
    let (buf, r) = f.read_at(IoBuf::zeroed(2), 0).await;
    assert_eq!(buf.len(), 2 * IO_ALIGN, "buffer is returned on error");
    match r {
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => {}
        other => panic!("reading past the end: {other:?}"),
    }
}

/// Unaligned offsets and lengths are refused before any I/O.
pub async fn unaligned_io_is_refused<H: Harness>(h: &mut H) {
    let path = h.fresh_dir().join("data");
    let f = must(h.fs().open(&path, create()), "open").await;
    let (_, r) = f.write_at(pattern(1, 1), 100).await;
    assert_eq!(r.map_err(|e| e.kind()), Err(ErrorKind::InvalidInput));
    let (_, r) = f.read_at(IoBuf::zeroed(1), 512).await;
    assert_eq!(r.map_err(|e| e.kind()), Err(ErrorKind::InvalidInput));
    assert_eq!(
        f.set_len(1000).await.map_err(|e| e.kind()),
        Err(ErrorKind::InvalidInput)
    );
    assert_eq!(must(f.size(), "size").await, 0, "nothing was written");
}

/// `set_len` truncates and extends; extended space reads as zeros.
pub async fn set_len_truncates_and_extends<H: Harness>(h: &mut H) {
    let path = h.fresh_dir().join("data");
    let f = must(h.fs().open(&path, create()), "open").await;
    write(&f, pattern(4, 5), 0, "write").await;
    must(f.set_len(IO_ALIGN as u64), "truncate").await;
    assert_eq!(must(f.size(), "size").await, IO_ALIGN as u64);
    must(f.set_len(3 * IO_ALIGN as u64), "extend").await;
    let tail = read(&f, 2, IO_ALIGN as u64, "read extension").await;
    assert!(tail.as_slice().iter().all(|&x| x == 0));
}

/// Opening a missing file without `create` fails with `NotFound`.
pub async fn open_missing_file_fails<H: Harness>(h: &mut H) {
    let path = h.fresh_dir().join("missing");
    match h.fs().open(&path, existing()).await {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => panic!("opening a missing file: {e}"),
        Ok(_) => panic!("opening a missing file succeeded"),
    }
}

/// Synced data is there after the file is closed and reopened.
pub async fn synced_data_survives_reopen<H: Harness>(h: &mut H) {
    let dir = h.fresh_dir();
    let path = dir.join("data");
    let written = {
        let f = must(h.fs().open(&path, create()), "open").await;
        let w = write(&f, pattern(2, 42), IO_ALIGN as u64, "write").await;
        must(f.sync_data(), "sync").await;
        must(h.fs().sync_dir(&dir), "sync dir").await;
        w
    };
    let f = must(h.fs().open(&path, existing()), "reopen").await;
    assert_eq!(must(f.size(), "size").await, 3 * IO_ALIGN as u64);
    assert_eq!(
        read(&f, 2, IO_ALIGN as u64, "read").await.as_slice(),
        written.as_slice()
    );
}

/// Rename replaces the target; remove deletes the file.
pub async fn rename_and_remove<H: Harness>(h: &mut H) {
    let dir = h.fresh_dir();
    let (a, b) = (dir.join("a"), dir.join("b"));
    {
        let fa = must(h.fs().open(&a, create()), "open a").await;
        write(&fa, pattern(1, 1), 0, "write a").await;
        must(fa.sync_data(), "sync a").await;
        let fb = must(h.fs().open(&b, create()), "open b").await;
        write(&fb, pattern(1, 2), 0, "write b").await;
        must(fb.sync_data(), "sync b").await;
    }
    must(h.fs().rename(&a, &b), "rename").await;
    must(h.fs().sync_dir(&dir), "sync dir").await;
    let fb = must(h.fs().open(&b, existing()), "open b").await;
    assert_eq!(
        read(&fb, 1, 0, "read b").await.as_slice(),
        pattern(1, 1).as_slice()
    );
    drop(fb);
    assert!(h.fs().open(&a, existing()).await.is_err(), "a is gone");
    must(h.fs().remove(&b), "remove").await;
    assert!(h.fs().open(&b, existing()).await.is_err(), "b is gone");
}

/// Many writes and reads in a row keep every block distinct.
pub async fn many_blocks<H: Harness>(h: &mut H) {
    let path = h.fresh_dir().join("data");
    let f = must(h.fs().open(&path, create()), "open").await;
    for i in 0..64u64 {
        write(&f, pattern(1, i as u8), i * IO_ALIGN as u64, "write").await;
    }
    must(f.sync_data(), "sync").await;
    for i in (0..64u64).rev() {
        let got = read(&f, 1, i * IO_ALIGN as u64, "read").await;
        assert_eq!(got.as_slice(), pattern(1, i as u8).as_slice(), "block {i}");
    }
}

/// Generates one `#[test]` per case. `$harness` builds a fresh [`Harness`];
/// `$run` drives a `Future<Output = ()>` to completion.
#[macro_export]
macro_rules! io_test_suite {
    ($harness:expr, $run:expr) => {
        $crate::io_test_suite!(@cases $harness, $run;
            write_then_read,
            overwrite_in_place,
            read_past_end_fails,
            unaligned_io_is_refused,
            set_len_truncates_and_extends,
            open_missing_file_fails,
            synced_data_survives_reopen,
            rename_and_remove,
            many_blocks,
        );
    };
    (@cases $harness:expr, $run:expr; $($case:ident),* $(,)?) => {
        $(
            #[test]
            fn $case() {
                let mut harness = $harness;
                ($run)($crate::testsuite::$case(&mut harness));
            }
        )*
    };
}
