//! The free disk space the engine leaves (decision `disk-reserve`).
//!
//! A disk that is full to the last byte is hard to get out of from inside
//! the engine: even deleting writes to the log first. So work that adds
//! data stops while some space is still free, and deleting, dropping and
//! compacting go on. It is checked when a request that adds data begins,
//! which asks the system one question that it answers from memory.
//!
//! The reserve is a promise about what the engine does, not about the
//! disk: other programs may fill it, and some work turns out larger than
//! it looked. Then a write fails, and [`crate::reopen`] takes over.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use urdr_storage_api::StorageError;
use urdr_txn::TxnError;

use crate::error::EngineError;
use crate::resources::storage_error;

/// Free disk space the engine leaves by default: 256 MiB.
pub const DEFAULT_DISK_RESERVE_BYTES: u64 = 256 << 20;

/// How many times its own size an XML document may take on disk with all
/// its indexes before its database is compacted: 3.8 times was measured
/// (`docs/guide/measurements.md`).
const XML_ON_DISK: u64 = 4;

/// The same for a document stored byte for byte: it is in the log and in
/// the data file until the next checkpoint.
const BINARY_ON_DISK: u64 = 2;

/// Bytes on disk a document of `len` bytes may take.
pub(crate) fn on_disk(len: usize, xml: bool) -> u64 {
    let times = if xml { XML_ON_DISK } else { BINARY_ON_DISK };
    (len as u64).saturating_mul(times)
}

/// Bytes free on the disk of `dir`, or `None` if the system does not say:
/// then nothing is refused for it.
pub(crate) fn free_space(dir: &Path) -> Option<u64> {
    fs4::available_space(dir).ok()
}

fn mib(bytes: u64) -> u64 {
    bytes.div_ceil(1 << 20)
}

/// The free disk space to leave, and the folders known to have less.
#[derive(Debug)]
pub(crate) struct DiskReserve {
    bytes: u64,
    low: Mutex<BTreeSet<PathBuf>>,
}

impl DiskReserve {
    pub(crate) fn new(bytes: u64) -> Self {
        Self {
            bytes,
            low: Mutex::default(),
        }
    }

    /// The free space to leave; 0 for none.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Refuses work that adds about `adding` bytes under `dir` if less
    /// than the reserve would be free then.
    ///
    /// # Errors
    /// `urdr:STOR0001`; nothing was changed.
    pub(crate) fn check(&self, dir: &Path, adding: u64) -> Result<(), EngineError> {
        if self.bytes == 0 {
            return Ok(());
        }
        self.check_free(dir, free_space(dir), adding)
    }

    /// [`check`](Self::check) with `free` bytes free, or `None` if the
    /// system does not say.
    fn check_free(&self, dir: &Path, free: Option<u64>, adding: u64) -> Result<(), EngineError> {
        let Some(free) = free else {
            return Ok(());
        };
        self.note(dir, free);
        if free.saturating_sub(adding) >= self.bytes {
            return Ok(());
        }
        let keeps = mib(self.bytes);
        Err(storage_error(if free < self.bytes {
            format!(
                "the server's disk is almost full: it keeps {keeps} MiB free ([storage] \
                 disk_reserve), and until there is more room only deleting works. Nothing \
                 was changed"
            )
        } else {
            format!(
                "the server's disk has no room for this: it needs up to {} MiB, and {keeps} \
                 MiB are kept free ([storage] disk_reserve). Nothing was changed",
                mib(adding)
            )
        }))
    }

    /// Logs once when the disk of `dir` gets low, and once when it has
    /// room again.
    fn note(&self, dir: &Path, free: u64) {
        let mut low = self.low.lock().unwrap_or_else(|e| e.into_inner());
        let was_low = low.contains(dir);
        // Room again only with some to spare: around the limit, every
        // checkpoint would log both lines otherwise.
        let enough = self.bytes.saturating_add(self.bytes / 4);
        let is_low = free < if was_low { enough } else { self.bytes };
        if is_low == was_low {
            return;
        }
        let shown = dir.display();
        if is_low {
            low.insert(dir.to_path_buf());
            tracing::warn!(
                "the disk of {shown} is almost full: {} MiB are free, less than the {} MiB of \
                 disk_reserve. Requests that add data are refused; reading, deleting and \
                 compacting go on",
                mib(free),
                mib(self.bytes)
            );
        } else {
            low.remove(dir);
            tracing::info!("the disk of {shown} has room again: data can be added");
        }
    }
}

/// Watches the free space while a database is copied, whose size nobody
/// knows before: the copy leaves out what was deleted.
pub(crate) struct CopyWatch {
    dir: PathBuf,
    /// Free space to leave.
    keep: u64,
    /// Bytes copied since the last look.
    since: usize,
}

impl CopyWatch {
    /// Bytes copied between two looks. The copy also keeps up to 64 MiB
    /// in memory that the disk does not have yet.
    const EVERY: usize = 16 << 20;

    pub(crate) fn new(dir: &Path, keep: u64) -> Self {
        Self {
            dir: dir.to_path_buf(),
            keep,
            since: 0,
        }
    }

    /// Notes that a record of `bytes` bytes is copied.
    ///
    /// # Errors
    /// If too little space is left to go on.
    pub(crate) fn copying(&mut self, bytes: usize) -> Result<(), TxnError> {
        self.since += bytes;
        if self.since < Self::EVERY {
            return Ok(());
        }
        self.since = 0;
        if self.keep > 0 && free_space(&self.dir).is_some_and(|free| free < self.keep) {
            return Err(TxnError::Storage(StorageError::Io(io::Error::new(
                io::ErrorKind::StorageFull,
                format!(
                    "the disk has no room for the copy: {} MiB must stay free",
                    mib(self.keep)
                ),
            ))));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn work_must_fit_beside_the_reserve() {
        let dir = tempfile::tempdir().unwrap();
        let some = DiskReserve::new(1);
        some.check(dir.path(), 0).unwrap();
        let e = some.check(dir.path(), u64::MAX).unwrap_err();
        assert!(e.message.contains("no room for this"), "{}", e.message);
        // That one request is too large does not make the disk low.
        assert!(some.low.lock().unwrap().is_empty());

        DiskReserve::new(0).check(dir.path(), u64::MAX).unwrap();
        // Nothing is refused because the system does not answer.
        let all = DiskReserve::new(u64::MAX);
        all.check(dir.path(), 0).unwrap_err();
        all.check_free(dir.path(), None, 0).unwrap();
    }

    #[test]
    fn a_low_disk_is_noted_until_it_has_room() {
        let dir = Path::new("disk");
        let reserve = DiskReserve::new(100);
        reserve.note(dir, 99);
        reserve.note(dir, 98);
        assert_eq!(reserve.low.lock().unwrap().len(), 1);
        reserve.note(dir, 124);
        assert_eq!(reserve.low.lock().unwrap().len(), 1);
        reserve.note(dir, 125);
        assert!(reserve.low.lock().unwrap().is_empty());
    }

    #[test]
    fn a_copy_stops_before_the_disk_is_full() {
        let dir = tempfile::tempdir().unwrap();
        let copy = |keep: u64| {
            let mut watch = CopyWatch::new(dir.path(), keep);
            (0..CopyWatch::EVERY / 1024).try_for_each(|_| watch.copying(1024))
        };
        copy(0).unwrap();
        copy(1).unwrap();
        let e = copy(u64::MAX).unwrap_err();
        assert!(e.to_string().contains("no room for the copy"), "{e}");
    }
}
