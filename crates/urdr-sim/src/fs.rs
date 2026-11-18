//! [`urdr_io::Fs`] and [`urdr_io::File`] on the simulated disk.
//!
//! Storage code is written against `urdr-io`'s traits. [`SimFs`] runs it on
//! [`SimDisk`] instead of a real disk, with the same fault model, so the
//! write-ahead log and page store can be crashed and replayed from a seed.
//!
//! The adapter follows the `urdr-io` contract:
//!
//! - offsets and lengths must be multiples of [`IO_ALIGN`](urdr_io::IO_ALIGN);
//! - reading past the end fails with [`io::ErrorKind::UnexpectedEof`];
//! - data is durable after [`File::sync_data`], directory entries after
//!   [`Fs::sync_dir`];
//! - a failed `sync_data` poisons the handle: later writes, `set_len` and
//!   syncs fail with [`urdr_io::poisoned_error`].
//!
//! Handles opened before [`SimDisk::crash`] fail afterwards; reopen the
//! file, as a restarted process would.

use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};

use urdr_io::{BufResult, DirectIo, File, Fs, IoBuf, OpenOptions, check_aligned, poisoned_error};

use crate::disk::{DiskError, Ino, SimDisk, name_hash};

fn to_io(e: DiskError) -> io::Error {
    match e {
        DiskError::NotFound(name) => {
            io::Error::new(io::ErrorKind::NotFound, format!("file not found: {name}"))
        }
        DiskError::Full => io::Error::new(io::ErrorKind::StorageFull, "disk full"),
        DiskError::Io(msg) => io::Error::other(msg),
    }
}

/// The simulated disk as an [`urdr_io::Fs`]. Clones share the disk.
#[derive(Debug, Clone)]
pub struct SimFs {
    disk: SimDisk,
}

impl SimFs {
    pub(crate) fn new(disk: SimDisk) -> Self {
        SimFs { disk }
    }

    /// The underlying disk, for crashes, fault injection and inspection.
    #[must_use]
    pub fn disk(&self) -> &SimDisk {
        &self.disk
    }
}

impl Fs for SimFs {
    type File = SimFile;

    async fn open(&self, path: &Path, options: OpenOptions) -> io::Result<SimFile> {
        self.disk.latency().await;
        self.disk
            .trace(0x0F ^ name_hash(path) ^ u64::from(options.create));
        let (ino, generation) = self.disk.open_ino(path, options.create).map_err(to_io)?;
        Ok(SimFile {
            disk: self.disk.clone(),
            name: path.to_path_buf(),
            ino,
            generation,
            direct: options.direct != DirectIo::Off,
            poisoned: Cell::new(false),
        })
    }

    async fn remove(&self, path: &Path) -> io::Result<()> {
        self.disk.remove(path).await.map_err(to_io)
    }

    async fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.disk.rename(from, to).await.map_err(to_io)
    }

    async fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        self.disk.sync_dir(dir).await;
        Ok(())
    }
}

/// An open file on the simulated disk. Not `Send`: it lives on the
/// simulator's single thread.
#[derive(Debug)]
pub struct SimFile {
    disk: SimDisk,
    /// The name it was opened under, for traces and error messages.
    name: PathBuf,
    ino: Ino,
    generation: u64,
    direct: bool,
    poisoned: Cell<bool>,
}

impl SimFile {
    fn live(&self) -> io::Result<()> {
        self.disk
            .check_handle(self.ino, self.generation)
            .map_err(to_io)
    }

    fn writable(&self) -> io::Result<()> {
        if self.poisoned.get() {
            return Err(poisoned_error());
        }
        self.live()
    }

    /// Whether a failed sync has poisoned this handle.
    #[must_use]
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.get()
    }
}

impl File for SimFile {
    async fn read_at(&self, mut buf: IoBuf, offset: u64) -> BufResult {
        if let Err(e) = check_aligned(offset, buf.len()) {
            return (buf, Err(e));
        }
        self.disk.latency().await;
        self.disk
            .trace(0xAD ^ name_hash(&self.name) ^ offset.rotate_left(17));
        if let Err(e) = self.live() {
            return (buf, Err(e));
        }
        let r = match self.disk.read_ino(self.ino, offset, buf.as_mut_slice()) {
            Ok(true) => Ok(()),
            Ok(false) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("read past the end of {}", self.name.display()),
            )),
            Err(e) => Err(to_io(e)),
        };
        (buf, r)
    }

    async fn write_at(&self, buf: IoBuf, offset: u64) -> BufResult {
        if let Err(e) = check_aligned(offset, buf.len()) {
            return (buf, Err(e));
        }
        if let Err(e) = self.writable() {
            return (buf, Err(e));
        }
        self.disk.latency().await;
        self.disk.trace(
            0x3E ^ name_hash(&self.name)
                ^ offset.rotate_left(17)
                ^ (buf.len() as u64).rotate_left(41),
        );
        let r = self.writable().and_then(|()| {
            self.disk
                .write_ino(self.ino, offset, buf.as_slice())
                .map_err(to_io)
        });
        (buf, r)
    }

    async fn sync_data(&self) -> io::Result<()> {
        self.writable()?;
        self.disk.latency().await;
        self.disk.trace(0x5C ^ name_hash(&self.name));
        self.writable()?;
        let r = self.disk.sync_ino(self.ino, &self.name).map_err(to_io);
        if r.is_err() {
            // The disk dropped the writes this sync covered; never let a
            // later sync report success for them.
            self.poisoned.set(true);
        }
        r
    }

    async fn set_len(&self, len: u64) -> io::Result<()> {
        check_aligned(len, 0)?;
        self.writable()?;
        self.disk.latency().await;
        self.disk
            .trace(0x1E ^ name_hash(&self.name) ^ len.rotate_left(23));
        self.writable()?;
        self.disk.set_len_ino(self.ino, len).map_err(to_io)
    }

    async fn size(&self) -> io::Result<u64> {
        self.disk.latency().await;
        self.live()?;
        self.disk.size_ino(self.ino).map_err(to_io)
    }

    fn is_direct(&self) -> bool {
        self.direct
    }
}
