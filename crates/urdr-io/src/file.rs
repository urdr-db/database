//! The file and file-system traits every I/O backend implements.

use std::future::Future;
use std::io;
use std::path::Path;

use crate::IoBuf;

/// The result of an I/O call that takes a buffer: the buffer comes back
/// whether or not the operation succeeded.
pub type BufResult = (IoBuf, io::Result<()>);

/// Whether to bypass the operating system's page cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DirectIo {
    /// Use the page cache.
    Off,
    /// Bypass the page cache where the file system allows it, and fall back
    /// to cached I/O where it does not. [`File::is_direct`] reports which.
    #[default]
    Prefer,
    /// Bypass the page cache or fail to open.
    Require,
}

/// How to open a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenOptions {
    /// Create the file if it does not exist.
    pub create: bool,
    /// Whether to bypass the page cache.
    pub direct: DirectIo,
}

/// An open file. Offsets and buffer lengths must be multiples of
/// [`IO_ALIGN`](crate::IO_ALIGN); anything else fails with
/// [`io::ErrorKind::InvalidInput`].
///
/// # Durability and failure
///
/// A write is durable only after a later [`sync_data`](Self::sync_data)
/// completes. If `sync_data` fails, the file is *poisoned*: the operating
/// system may already have dropped the unwritten data, so every later
/// write, `set_len` and `sync_data` fails too. Recovery means reopening the
/// file and replaying the write-ahead log.
///
/// Futures are not required to be `Send`, so the simulator's single-threaded
/// executor can drive them.
pub trait File {
    /// Fills `buf` from `offset`. Reading past the end of the file fails with
    /// [`io::ErrorKind::UnexpectedEof`].
    fn read_at(&self, buf: IoBuf, offset: u64) -> impl Future<Output = BufResult>;

    /// Writes all of `buf` at `offset`, extending the file if needed.
    fn write_at(&self, buf: IoBuf, offset: u64) -> impl Future<Output = BufResult>;

    /// Writes each of `bufs` at its offset, in any order, as
    /// [`write_at`](Self::write_at) does one. After an error, any of them
    /// may be written or not.
    ///
    /// By default one after the other. A backend overrides it when it can
    /// do all of them without coming back to the caller in between, whose
    /// thread may be busy with something else.
    fn write_each(&self, bufs: Vec<(IoBuf, u64)>) -> impl Future<Output = io::Result<()>> {
        async move {
            for (buf, offset) in bufs {
                self.write_at(buf, offset).await.1?;
            }
            Ok(())
        }
    }

    /// Makes every completed write durable: `fdatasync` on Linux,
    /// `F_FULLFSYNC` on macOS, `FlushFileBuffers` on Windows.
    fn sync_data(&self) -> impl Future<Output = io::Result<()>>;

    /// Truncates or extends the file to `len` bytes.
    fn set_len(&self, len: u64) -> impl Future<Output = io::Result<()>>;

    /// The file's length in bytes.
    fn size(&self) -> impl Future<Output = io::Result<u64>>;

    /// Whether reads and writes bypass the page cache.
    fn is_direct(&self) -> bool;
}

/// A file system: where files are opened, created, renamed and removed.
///
/// Changes to a directory's entries (create, rename, remove) are durable
/// only after [`sync_dir`](Self::sync_dir) on the parent directory.
pub trait Fs {
    /// The file type this file system opens.
    type File: File;

    /// Opens a file.
    fn open(
        &self,
        path: &Path,
        options: OpenOptions,
    ) -> impl Future<Output = io::Result<Self::File>>;

    /// Removes a file.
    fn remove(&self, path: &Path) -> impl Future<Output = io::Result<()>>;

    /// Renames a file, replacing `to` if it exists.
    fn rename(&self, from: &Path, to: &Path) -> impl Future<Output = io::Result<()>>;

    /// Makes changes to the entries of directory `dir` durable.
    fn sync_dir(&self, dir: &Path) -> impl Future<Output = io::Result<()>>;
}

/// Checks the alignment rule shared by every backend.
pub fn check_aligned(offset: u64, len: usize) -> io::Result<()> {
    let align = crate::IO_ALIGN as u64;
    if offset % align != 0 || (len as u64) % align != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unaligned I/O: offset {offset}, length {len} (must be multiples of {align})"),
        ));
    }
    Ok(())
}

/// The error returned by every write to a poisoned file.
pub fn poisoned_error() -> io::Error {
    io::Error::other("file is poisoned after a failed sync; reopen it and recover from the WAL")
}
