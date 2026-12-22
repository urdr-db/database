//! The lock on the folder that holds the databases: one engine at a time
//! may have it open.
//!
//! Opening a database changes its files: recovery replays the log, rolls
//! back what had not committed and starts the log's next epoch. A second
//! engine doing so beside a running one leaves files that neither can
//! read, so the folder is locked before any database in it is opened.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::Path;

use crate::error::EngineError;
use crate::resources::{io_error, storage_error};

/// The locked file's name. A database's directory never has a `#` in its
/// name, and only directories are databases.
const LOCK_FILE: &str = "#lock";

/// A locked folder, until dropped. The system also gives the lock back
/// when the process ends, however it ends, so a crash never leaves the
/// folder locked; the empty file stays and means nothing by itself.
#[derive(Debug)]
pub(crate) struct FolderLock {
    _file: File,
}

impl FolderLock {
    /// Locks `root`, which must exist, without waiting.
    ///
    /// A file system that has no locks at all is used without one, as
    /// refusing would leave its databases out of reach.
    ///
    /// # Errors
    /// `urdr:STOR0001` if another engine has the folder open, or if the
    /// file cannot be made or locked.
    pub(crate) fn take(root: &Path) -> Result<Self, EngineError> {
        let path = root.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| io_error("open", &path, &e))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(storage_error(format!(
                "the databases in {} are already in use by another urdr server or upgrade; \
                 stop it first, or use another data directory",
                root.display()
            ))),
            Err(TryLockError::Error(e)) if e.kind() == ErrorKind::Unsupported => {
                Ok(Self { _file: file })
            }
            Err(TryLockError::Error(e)) => Err(io_error("lock", &path, &e)),
        }
    }
}
