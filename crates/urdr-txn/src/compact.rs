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
//! 1. `compact.ready` (the copy's directory and file names): delete the old
//!    log (`Wal::remove_files`: every segment, newest first so a retry finds
//!    the rest, then its control file), then rename the marker to
//!    `compact.moving`.
//! 2. `compact.moving`: move each file of the copy into the directory,
//!    replacing the old data file, then delete the marker.
//!
//! Each step skips what an earlier, interrupted attempt already did.
//!
//! [`Database::backup_into`] makes the same copy as a backup (decision
//! `database-backup`): no marker, so nothing swaps it in, and the database
//! goes on as before once it returns.

use std::io;
use std::path::{Path, PathBuf};

use urdr_bufmgr::btree::{BTree, BulkLoad};
use urdr_io::{DirectIo, File, Fs, IO_ALIGN, IoBuf, OpenOptions};
use urdr_storage_api::{ChecksumAlgorithm, StorageBackend};
use urdr_wal::Wal;

use crate::db::{DATA_FILE, Database, DbConfig};
use crate::error::{Result, TxnError, corrupt};
use crate::vtree::{SETTLED, VTree, Version};

/// Marker file: the copy is complete and durable; the old log goes next.
pub const COMPACT_READY: &str = "compact.ready";
/// Marker file: the old log is gone; the copy's files move in next.
pub const COMPACT_MOVING: &str = "compact.moving";

const MARKER_MAGIC: [u8; 8] = *b"URDRCPT\n";
/// Records copied per batch.
const BATCH: usize = 4096;
/// The copy checkpoints after this much log, like the server (decision 62).
const CHECKPOINT_LOG_BYTES: u64 = 256 * 1024 * 1024;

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
    let target = PathBuf::from(lines.next().unwrap_or_default());
    let names = lines.map(str::to_owned).collect();
    Ok((target, names))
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

/// Finishes a compaction whose copy is complete: swaps the copy's files
/// into `dir`. Does nothing when `dir` has no marker. [`Database::open`]
/// calls this first, so a crash during a swap is finished on the next open.
pub(crate) async fn finish_swap<F: Fs>(fs: &F, dir: &Path) -> Result<()> {
    let ready = dir.join(COMPACT_READY);
    let moving = dir.join(COMPACT_MOVING);
    if read_marker(fs, &moving).await?.is_none() {
        let Some(_) = read_marker(fs, &ready).await? else {
            return Ok(());
        };
        // Step 1: the old log goes, every segment of it, so none is left to
        // be read as part of the copy's log, which has the same database ID.
        Wal::remove_files(fs, dir).await?;
        fs.rename(&ready, &moving).await.map_err(io_err)?;
        fs.sync_dir(dir).await.map_err(io_err)?;
    }
    // Step 2: the copy moves in.
    let Some((target, names)) = read_marker(fs, &moving).await? else {
        return Err(corrupt("compaction marker vanished during the swap"));
    };
    for name in &names {
        match fs.rename(&target.join(name), &dir.join(name)).await {
            Ok(()) => {}
            // Moved by an earlier attempt.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(e)),
        }
    }
    fs.sync_dir(dir).await.map_err(io_err)?;
    fs.sync_dir(&target).await.map_err(io_err)?;
    fs.remove(&moving).await.map_err(io_err)?;
    fs.sync_dir(dir).await.map_err(io_err)?;
    Ok(())
}

impl<F: Fs + Clone> Database<F> {
    /// Copies the database, packed, into `target`, an existing empty
    /// directory, and marks the copy as ready. The next
    /// [`open`](Self::open) of this database's directory swaps it in.
    ///
    /// The copy holds the newest committed version of every record of
    /// every tree, without old versions or undo pages, in pages filled in
    /// key order. Trees opened through [`VTree::named`] are copied as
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
        self.compact_into_mapped(fs, target, config, &mut |_, _, v| Ok(Some(v)))
            .await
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
            if s.copying {
                return Err(TxnError::Busy("a backup is copying the database".into()));
            }
            s.retired = true;
        }
        let r = self.copy_into(fs, target, config, map).await;
        if r.is_err() {
            self.inner.state.borrow_mut().retired = false;
        }
        r
    }

    /// Copies the database, packed, into `target`, an existing empty
    /// directory, as [`compact_into`](Self::compact_into) does, but as a
    /// backup: the copy is not swapped in, and this handle goes on as
    /// before once it returns. `target` then holds a database that
    /// [`open`](Self::open) opens as it was when the copy began (decision
    /// `database-backup`).
    ///
    /// No transaction may be running. New ones fail with
    /// [`TxnError::Busy`] until this returns, because the trees that are
    /// not versioned are copied as they are at each moment. Readers keep
    /// working. If it fails, delete what was written to `target`.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a transaction or another backup runs,
    /// [`TxnError::Retired`] after a compaction, and any storage error.
    pub async fn backup_into(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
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
            if s.copying {
                return Err(TxnError::Busy("a backup is copying the database".into()));
            }
            s.copying = true;
        }
        let r = self
            .copy_files(fs, target, config, &mut |_, _, v| Ok(Some(v)))
            .await;
        self.inner.state.borrow_mut().copying = false;
        r.map(|(stats, _)| stats)
    }

    async fn copy_into(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
        map: &mut RecordMap<'_>,
    ) -> Result<CompactStats> {
        let (stats, names) = self.copy_files(fs, target, config, map).await?;
        let marker = encode_marker(target, &names)?;
        let dir = self.dir();
        let tmp = dir.join(format!("{COMPACT_READY}.tmp"));
        write_file(fs, &tmp, &marker).await?;
        fs.rename(&tmp, &dir.join(COMPACT_READY))
            .await
            .map_err(io_err)?;
        fs.sync_dir(dir).await.map_err(io_err)?;
        Ok(stats)
    }

    /// Writes the packed copy into `target` and makes it durable. Returns
    /// what was copied and the names of the copy's files.
    async fn copy_files(
        &self,
        fs: &F,
        target: &Path,
        config: DbConfig,
        map: &mut RecordMap<'_>,
    ) -> Result<(CompactStats, Vec<String>)> {
        self.checkpoint().await?;
        let mut stats = CompactStats {
            pages_before: self.trees().buffers().backend().page_count(),
            ..CompactStats::default()
        };
        let database_id = self.trees().buffers().backend().header().database_id;
        let copy = Database::create(fs, target, database_id, config).await?;
        let snapshot = self.snapshot();
        for (name, root, versioned) in self.named_trees().await? {
            stats.trees += 1;
            let to = copy.named_tree(&name).await?;
            if versioned {
                copy.mark_versioned(&name).await?;
            }
            let from = BTree::open(root);
            // The copy is not used before its final checkpoint, and a
            // crash before then discards it, so its pages need no log.
            let mut load = BulkLoad::new(copy.trees(), to).await?;
            let mut start: Vec<u8> = Vec::new();
            loop {
                let batch = if versioned {
                    VTree::new(from)
                        .range_limit(self, &snapshot, &start, None, BATCH)
                        .await?
                } else {
                    let mut out = Vec::new();
                    from.scan(self.trees(), &start, |k, v| {
                        out.push((k.to_vec(), v.to_vec()));
                        out.len() < BATCH
                    })
                    .await?;
                    out
                };
                let Some((last, _)) = batch.last() else { break };
                start = last.clone();
                start.push(0);
                for (k, v) in batch.iter() {
                    let Some(v) = map(&name, k, v.clone())? else {
                        continue;
                    };
                    let stored = if versioned {
                        Version {
                            tombstone: false,
                            writer: SETTLED,
                            undo: 0,
                            value: v,
                        }
                        .encode()
                    } else {
                        v
                    };
                    load.push(copy.trees(), k, &stored).await?;
                    stats.records += 1;
                }
                // The copy never reads its pages again. Write them back in
                // runs of neighbours, several runs at once, while half the
                // cache is still free: a full cache evicts them one page
                // and one wait at a time, which made compacting the 1 GB
                // dictionary with a 128 MiB cache for the copy 15 s slower.
                let pages = copy.trees().buffers();
                if pages.dirty_pages() >= config.buffer.capacity / 2 {
                    pages.flush_all().await?;
                }
                copy.checkpoint_if_due(CHECKPOINT_LOG_BYTES).await?;
                if batch.len() < BATCH {
                    break;
                }
            }
            load.finish(copy.trees()).await?;
        }
        drop(snapshot);
        copy.checkpoint().await?;
        copy.trees().buffers().backend().trim().await?;
        stats.pages_after = copy.trees().buffers().backend().page_count();
        let mut names = vec![DATA_FILE.to_owned()];
        names.extend(Wal::file_names(fs, target).await?);
        drop(copy);
        fs.sync_dir(target).await.map_err(io_err)?;
        Ok((stats, names))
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
        assert_eq!(t, PathBuf::from("/db/compact"));
        assert_eq!(n, names);
        let mut bad = b.clone();
        bad[20] ^= 1;
        assert!(decode_marker(&bad).is_err());
        assert!(decode_marker(&b[..8]).is_err());
    }
}
