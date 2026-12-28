//! Compaction: copying a database, packed, into fresh files that replace
//! the old ones (decision 77).
//!
//! A database file only grows: pages freed by garbage collection are
//! reused, but the file keeps its length, and pages filled by keys arriving
//! in random order stay partly empty. [`Database::compact_into`] copies the
//! newest committed version of every record, in key order, into a new
//! database in another directory, so its pages come out nearly full and it
//! carries no old versions or undo pages. The next [`Database::open`] of
//! the original directory swaps the copy in.
//!
//! The swap survives a crash at any point. A marker file in the database
//! directory, written only once the copy is durable, says that the copy is
//! complete; from then on the copy wins:
//!
//! 1. `compact.ready` (the copy's directory and file names): see that the
//!    copy is there, in this directory, wherever that is now; delete the old
//!    log (`Wal::remove_files`: every segment, newest first so a retry finds
//!    the rest, then its control file), then rename the marker to
//!    `compact.moving`.
//! 2. `compact.moving`: move each file of the copy into the directory,
//!    replacing the old data file, then delete the marker.
//!
//! Each step skips what an earlier, interrupted attempt already did.
//!
//! [`Database::begin_compaction`] makes the copy while transactions go on
//! (decision `online-compaction`): what they change meanwhile is read again
//! and put into the copy, until so little is left that the last of it is
//! read with the database closed to transactions.
//!
//! [`Database::backup_into`] makes the same copy as a backup (decision
//! `database-backup`): no marker, so nothing swaps it in, and the database
//! goes on as before, also while it is copied (decision `copy-in-pieces`).

use std::io;
use std::path::{Path, PathBuf};

use urdr_io::{DirectIo, File, Fs, IO_ALIGN, IoBuf, OpenOptions};
use urdr_storage_api::ChecksumAlgorithm;
use urdr_wal::Wal;

use crate::copy::{CopyFiles, CopyReader, CopyWriter};
use crate::db::{Database, DbConfig};
use crate::error::{Result, TxnError, corrupt};

/// Marker file: the copy is complete and durable; the old log goes next.
pub const COMPACT_READY: &str = "compact.ready";
/// Marker file: the old log is gone; the copy's files move in next.
pub const COMPACT_MOVING: &str = "compact.moving";

const MARKER_MAGIC: [u8; 8] = *b"URDRCPT\n";
/// Bytes of records copied at a time.
const PIECE_BYTES: usize = 1024 * 1024;

/// Changes records as a compaction copies them: called with each record's
/// tree name, key and newest committed value, it returns the value to
/// write, or `None` to leave the record out. Keys cannot change, since the
/// copy is written in key order. An upgrade of the data format uses this
/// (decision `format-upgrade`).
pub type RecordMap<'a> = dyn FnMut(&str, &[u8], Vec<u8>) -> Result<Option<Vec<u8>>> + 'a;

/// What a compaction copied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactStats {
    /// Named trees copied.
    pub trees: usize,
    /// Records copied.
    pub records: u64,
    /// Pages of the old data file.
    pub pages_before: u64,
    /// Pages of the copy's data file.
    pub pages_after: u64,
}

fn opts(create: bool) -> OpenOptions {
    OpenOptions {
        create,
        direct: DirectIo::Prefer,
    }
}

fn io_err(e: io::Error) -> TxnError {
    TxnError::Storage(e.into())
}

/// The marker's contents: the copy's directory, then its file names.
fn encode_marker(target: &Path, names: &[String]) -> Result<Vec<u8>> {
    let target = target
        .to_str()
        .ok_or_else(|| corrupt("the compaction directory is not UTF-8"))?;
    let mut payload = target.to_owned();
    for n in names {
        payload.push('\n');
        payload.push_str(n);
    }
    let len = u32::try_from(payload.len()).map_err(|_| corrupt("compaction marker too long"))?;
    let mut out = Vec::with_capacity(16 + payload.len());
    out.extend_from_slice(&MARKER_MAGIC);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(
        &ChecksumAlgorithm::Crc32c
            .checksum(payload.as_bytes())
            .to_le_bytes(),
    );
    out.extend_from_slice(payload.as_bytes());
    let padded = out.len().div_ceil(IO_ALIGN) * IO_ALIGN;
    out.resize(padded, 0);
    Ok(out)
}

/// The name of the copy's directory, and its files. The marker has the path
/// of that directory as it was when the copy was made. The database
/// directory, which it is in, may have been moved or copied since, and what
/// is at the old path then belongs to another database.
fn decode_marker(b: &[u8]) -> Result<(PathBuf, Vec<String>)> {
    if b.len() < 16 || b[0..8] != MARKER_MAGIC {
        return Err(corrupt("compaction marker has a bad magic"));
    }
    let len = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize;
    let crc = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
    let payload = b
        .get(16..16 + len)
        .ok_or_else(|| corrupt("compaction marker is cut short"))?;
    if ChecksumAlgorithm::Crc32c.checksum(payload) != crc {
        return Err(corrupt("compaction marker checksum mismatch"));
    }
    let text =
        std::str::from_utf8(payload).map_err(|_| corrupt("compaction marker is not UTF-8"))?;
    let mut lines = text.split('\n');
    let name = Path::new(lines.next().unwrap_or_default())
        .file_name()
        .ok_or_else(|| corrupt("compaction marker names no directory"))?;
    let names = lines.map(str::to_owned).collect();
    Ok((name.into(), names))
}

async fn write_file<F: Fs>(fs: &F, path: &Path, data: &[u8]) -> Result<()> {
    let f = fs.open(path, opts(true)).await.map_err(io_err)?;
    let mut buf = IoBuf::with_len(data.len());
    buf.as_mut_slice()[..data.len()].copy_from_slice(data);
    let (_, r) = f.write_at(buf, 0).await;
    r.map_err(io_err)?;
    f.sync_data().await.map_err(io_err)?;
    Ok(())
}

/// Reads a marker, or `None` if there is none.
async fn read_marker<F: Fs>(fs: &F, path: &Path) -> Result<Option<(PathBuf, Vec<String>)>> {
    let f = match fs.open(path, opts(false)).await {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(e)),
    };
    let size = f.size().await.map_err(io_err)?;
    let len = usize::try_from(size).map_err(|_| corrupt("compaction marker too long"))?;
    if len == 0 || len % IO_ALIGN != 0 {
        return Err(corrupt("compaction marker has a bad length"));
    }
    let (buf, r) = f.read_at(IoBuf::with_len(len), 0).await;
    r.map_err(io_err)?;
    decode_marker(&buf.as_slice()[..len]).map(Some)
}

async fn is_there<F: Fs>(fs: &F, path: &Path) -> Result<bool> {
    match fs.open(path, opts(false)).await {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io_err(e)),
    }
}

/// How many of the files `names` are in `place`.
async fn how_many<F: Fs>(fs: &F, place: &Path, names: &[String]) -> Result<usize> {
    let mut found = 0;
    for name in names {
        found += usize::from(is_there(fs, &place.join(name)).await?);
    }
    Ok(found)
}

/// The error for a swap whose copy is not whole. Nothing may be changed
/// then: what is there may be all there is of the database.
fn incomplete(copy: &Path) -> TxnError {
    corrupt(format!(
        "a compaction was interrupted, and files of its finished copy are missing in {}",
        copy.display()
    ))
}

/// Finishes a compaction whose copy is complete: swaps the copy's files
/// into `dir`. Does nothing when `dir` has no marker. [`Database::open`]
/// calls this first, so a crash during a swap is finished on the next open.
pub(crate) async fn finish_swap<F: Fs>(fs: &F, dir: &Path) -> Result<()> {
    let ready = dir.join(COMPACT_READY);
    let moving = dir.join(COMPACT_MOVING);
    if read_marker(fs, &moving).await?.is_none() {
        let Some((name, names)) = read_marker(fs, &ready).await? else {
            return Ok(());
        };
        let copy = dir.join(name);
        if how_many(fs, &copy, &names).await? < names.len() {
            return Err(incomplete(&copy));
        }
        // Step 1: the old log goes, every segment of it, so none is left to
        // be read as part of the copy's log, which has the same database ID.
        Wal::remove_files(fs, dir).await?;
        fs.rename(&ready, &moving).await.map_err(io_err)?;
        fs.sync_dir(dir).await.map_err(io_err)?;
    }
    // Step 2: the copy moves in.
    let Some((name, names)) = read_marker(fs, &moving).await? else {
        return Err(corrupt("compaction marker vanished during the swap"));
    };
    let copy = dir.join(name);
    for name in &names {
        match fs.rename(&copy.join(name), &dir.join(name)).await {
            Ok(()) => {}
            // Moved by an earlier attempt.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(e)),
        }
    }
    if how_many(fs, dir, &names).await? < names.len() {
        return Err(incomplete(&copy));
    }
    fs.sync_dir(dir).await.map_err(io_err)?;
    // The copy's directory is empty now, and may be gone since an earlier
    // attempt.
    match fs.sync_dir(&copy).await {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_err(e)),
        _ => {}
    }
    fs.remove(&moving).await.map_err(io_err)?;
    fs.sync_dir(dir).await.map_err(io_err)?;
    Ok(())
}

impl<F: Fs + Clone> Database<F> {
    /// Copies the database, packed, into `target`, an existing empty
    /// directory inside this one, and marks the copy as ready. The next
    /// [`open`](Self::open) of this database's directory swaps it in.
    ///
    /// The copy holds the newest committed version of every record of
    /// every tree, without old versions or undo pages, in pages filled in
    /// key order. Trees opened through
    /// [`VTree::named`](crate::VTree::named) are copied as
    /// versioned trees; other named trees are copied byte for byte.
    ///
    /// No transaction may be running, and this handle refuses new ones
    /// from the start: a change committed during the copy would be lost.
    /// Readers keep working. Once this returns, drop every handle to the
    /// database and open it again. If it fails, the database stays as it
    /// was and takes transactions again; delete what was written to
    /// `target` before trying again.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a transaction runs, and any storage error.
    pub async fn compact_into(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
    ) -> Result<CompactStats> {
        self.compact(fs, target, config, None).await
    }

    /// [`compact_into`](Self::compact_into), passing every record through
    /// `map` on its way into the copy, which may change its value or leave
    /// it out. If `map` fails, the compaction fails as any other would.
    ///
    /// # Errors
    /// As for [`compact_into`](Self::compact_into), and whatever `map`
    /// returns.
    pub async fn compact_into_mapped(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
        map: &mut RecordMap<'_>,
    ) -> Result<CompactStats> {
        self.compact(fs, target, config, Some(map)).await
    }

    async fn compact(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
        map: Option<&mut RecordMap<'_>>,
    ) -> Result<CompactStats> {
        self.reap().await?;
        {
            let mut s = self.inner.state.borrow_mut();
            if !s.active.is_empty() {
                return Err(TxnError::Busy(format!(
                    "{} transactions are running",
                    s.active.len()
                )));
            }
            if s.retired {
                return Err(TxnError::Retired);
            }
            if s.copying > 0 {
                return Err(TxnError::Busy("a backup is copying the database".into()));
            }
            s.retired = true;
        }
        let r = self.copy_into(fs, target, config, map).await;
        if r.is_err() {
            // If the marker cannot be taken back, the next open swaps the
            // copy in, so the database must stay as it is until then.
            let _ = self.go_on_without_copy(fs).await;
        }
        r
    }

    /// Marks `copy` as the database's new files: the next
    /// [`open`](Self::open) of this directory swaps it in. The copy must
    /// hold the last changes ([`CopyReader::last_changes`]). Drop every
    /// handle to the database then and open it again.
    ///
    /// # Errors
    /// Storage errors; call [`go_on_without_copy`](Self::go_on_without_copy)
    /// to use the database on.
    pub async fn use_copy(&self, fs: &F, copy: &CopyFiles) -> Result<()> {
        let marker = encode_marker(&copy.target, &copy.names)?;
        let dir = self.dir();
        if copy.target.parent() != Some(dir) {
            return Err(corrupt(format!(
                "the copy in {} is not inside the database directory",
                copy.target.display()
            )));
        }
        let tmp = dir.join(format!("{COMPACT_READY}.tmp"));
        write_file(fs, &tmp, &marker).await?;
        fs.rename(&tmp, &dir.join(COMPACT_READY))
            .await
            .map_err(io_err)?;
        fs.sync_dir(dir).await.map_err(io_err)
    }

    /// Takes transactions again after a compaction that got as far as
    /// [`CopyReader::last_changes`] failed. Takes back what marks the copy
    /// first, so that no later open swaps it in and loses what is
    /// committed from here on.
    ///
    /// # Errors
    /// Storage errors. The database then keeps refusing transactions.
    pub async fn go_on_without_copy(&self, fs: &F) -> Result<()> {
        match fs.remove(&self.dir().join(COMPACT_READY)).await {
            Ok(()) => fs.sync_dir(self.dir()).await.map_err(io_err)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(e)),
        }
        self.inner.state.borrow_mut().retired = false;
        Ok(())
    }

    /// Copies the database, packed, into `target`, an existing empty
    /// directory, as [`compact_into`](Self::compact_into) does, but as a
    /// backup: the copy is not swapped in, and this handle goes on as
    /// before. `target` then holds a database that [`open`](Self::open)
    /// opens as it was when the copy began (decision `database-backup`).
    ///
    /// Transactions may run meanwhile: what they had not committed when
    /// the copy began is not in it (decision `copy-in-pieces`). If it
    /// fails, delete what was written to `target`.
    ///
    /// A caller that must do other work on this thread between two pieces,
    /// or write the copy on another thread, uses
    /// [`begin_copy`](Self::begin_copy) and [`CopyWriter`] itself.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a tree is being rebuilt,
    /// [`TxnError::Retired`] after a compaction, and any storage error.
    pub async fn backup_into(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
    ) -> Result<CompactStats> {
        let reader = self.begin_copy().await?;
        self.write_copy(fs, target, config, reader, None)
            .await
            .map(|copy| copy.stats)
    }

    async fn copy_into(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
        map: Option<&mut RecordMap<'_>>,
    ) -> Result<CompactStats> {
        self.checkpoint().await?;
        let reader = self.read_retired().await?;
        let copy = self.write_copy(fs, target, config, reader, map).await?;
        self.use_copy(fs, &copy).await?;
        Ok(copy.stats)
    }

    /// Writes everything `reader` reads into `target` and makes it
    /// durable.
    async fn write_copy(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
        mut reader: CopyReader<F>,
        mut map: Option<&mut RecordMap<'_>>,
    ) -> Result<CopyFiles> {
        let mut writer =
            CopyWriter::create(fs, target, reader.database_id(), reader.pages(), config).await?;
        while let Some(piece) = reader.next(PIECE_BYTES).await? {
            writer.add_mapped(piece, map.as_deref_mut()).await?;
        }
        drop(reader);
        writer.finish().await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn markers_round_trip_and_reject_damage() {
        let names = vec!["data.urdr".to_owned(), "wal.ctl".to_owned()];
        let b = encode_marker(Path::new("/db/compact"), &names).unwrap();
        assert_eq!(b.len() % IO_ALIGN, 0);
        let (t, n) = decode_marker(&b).unwrap();
        assert_eq!(t, PathBuf::from("compact"));
        assert_eq!(n, names);
        let mut bad = b.clone();
        bad[20] ^= 1;
        assert!(decode_marker(&bad).is_err());
        assert!(decode_marker(&b[..8]).is_err());
    }
}
