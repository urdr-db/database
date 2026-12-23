//! Copying a database a piece at a time, while it goes on (decision
//! `copy-in-pieces`).
//!
//! A backup and a compaction both write a packed copy of the newest
//! committed records into a fresh database. The two halves of that work
//! are apart here:
//!
//! - [`CopyReader`] reads the records as of one moment, a [`CopyPiece`] at
//!   a time. It holds a [`Snapshot`], so whatever commits between two
//!   pieces does not show in them, and garbage collection keeps the older
//!   versions it still has to read until it is dropped. Transactions run
//!   as ever meanwhile.
//! - [`CopyWriter`] writes the pieces into the copy. It is a database of
//!   its own and touches nothing of the one being read, so it can run on
//!   another thread: pieces are plain data.
//!
//! A compaction must hold everything at its end, not its beginning. So the
//! database also notes which records change while it is copied
//! ([`Database::begin_compaction`]); the reader reads those again
//! ([`CopyReader::changes`]) and the writer puts them in place
//! ([`CopyWriter::apply`]). Each round leaves less to do. The last one is
//! read with the database closed to transactions
//! ([`CopyReader::last_changes`]), so nothing is missing (decision
//! `online-compaction`).
//!
//! Trees that are not versioned have no older versions to read later. They
//! are small (names, paths, marks), so the reader copies them whole when
//! it begins. What an unfinished transaction added to them may be in the
//! copy, as it stays in the database when a transaction is rolled back.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

use urdr_bufmgr::btree::{BTree, BulkLoad};
use urdr_io::Fs;
use urdr_storage_api::StorageBackend;
use urdr_wal::Wal;

use crate::compact::{CompactStats, RecordMap};
use crate::db::{DATA_FILE, Database, DbConfig};
use crate::error::{Result, TxnError, corrupt};
use crate::txn::Snapshot;
use crate::vtree::{SETTLED, VTree, Version, resolve};

/// The copy checkpoints after this much log, like the server (decision 62).
const CHECKPOINT_LOG_BYTES: u64 = 256 * 1024 * 1024;

/// Changed records put into the copy before its log may be written.
const RECORDS_AT_ONCE: usize = 1024;

/// How many writers a [`CopyReader`] remembers whether it sees. Forgetting
/// them only costs looking their outcomes up again.
const WRITERS_REMEMBERED: usize = 64 * 1024;

/// Leaves of a tree a [`CopyReader`] reads at once, ahead of where it is
/// (512 KiB). One after the other, waiting for the disk took two thirds of
/// a backup.
const READ_AHEAD: usize = 64;

/// Some records of one tree, in key order, as a [`CopyReader`] read them.
#[derive(Debug)]
pub struct CopyPiece {
    /// The tree's name.
    tree: String,
    /// Whether the tree's records are versioned ones.
    versioned: bool,
    /// The first piece of its tree.
    first: bool,
    /// The last piece of its tree.
    last: bool,
    /// Keys, and values as the copy stores them.
    records: Vec<(Vec<u8>, Vec<u8>)>,
}

/// Records of one tree that changed: each key with what the copy stores
/// for it, or `None` where the record is gone.
type Changed = BTreeMap<Vec<u8>, Option<Vec<u8>>>;

/// What changed in the database since a [`CopyReader`] made by
/// [`Database::begin_compaction`] read it, for [`CopyWriter::apply`].
#[derive(Debug, Default)]
pub struct CopyChanges {
    /// Changed records of versioned trees, by tree name.
    records: BTreeMap<String, Changed>,
    /// Bytes of keys and values in `records`.
    bytes: usize,
    /// The trees that are not versioned, whole.
    plain: Vec<CopyPiece>,
}

impl CopyChanges {
    /// Records that changed.
    pub fn len(&self) -> usize {
        self.records.values().map(BTreeMap::len).sum()
    }

    /// Bytes of their keys and values.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Adds changes read later, which take the place of earlier ones of the
    /// same records.
    pub fn add(&mut self, later: CopyChanges) {
        for (tree, records) in later.records {
            let mine = self.records.entry(tree).or_default();
            for (key, value) in records {
                self.bytes += bytes_of(&key, value.as_ref());
                if let Some(old) = mine.insert(key, value) {
                    self.bytes -= old.map_or(0, |v| v.len());
                }
            }
        }
        if !later.plain.is_empty() {
            self.plain = later.plain;
        }
    }

    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty() && self.plain.is_empty()
    }
}

/// Bytes of a changed record.
fn bytes_of(key: &[u8], value: Option<&Vec<u8>>) -> usize {
    key.len() + value.map_or(0, Vec::len)
}

/// A finished copy: a database of its own, closed and durable.
#[derive(Debug)]
pub struct CopyFiles {
    /// What was copied.
    pub stats: CompactStats,
    /// The copy's directory.
    pub(crate) target: PathBuf,
    /// The names of its files.
    pub(crate) names: Vec<String>,
}

impl CopyPiece {
    /// Bytes of keys and values.
    pub fn bytes(&self) -> usize {
        self.records.iter().map(|(k, v)| k.len() + v.len()).sum()
    }
}

/// Reads the records of a database as of the moment it was made
/// ([`Database::begin_copy`]), a piece at a time.
pub struct CopyReader<F: Fs + Clone> {
    db: Database<F>,
    snapshot: Snapshot,
    /// The trees still to read, by name, the one being read first.
    trees: VecDeque<Source>,
    /// Where the next piece of the first of `trees` starts, or `None` when
    /// nothing of it was read yet.
    next: Option<Vec<u8>>,
    /// The last key of that tree which was read ahead.
    ahead: Option<Vec<u8>>,
    /// Whether the snapshot sees what each of these writers wrote. That
    /// never changes: a writer that had not committed then commits later
    /// than the snapshot, if at all.
    seen: HashMap<u64, bool>,
    pages: u64,
    database_id: [u8; 16],
    /// Whether this copy is for a compaction, which follows the changes
    /// made since it began ([`State::changed`](crate::db::State)).
    follows: bool,
}

impl<F: Fs + Clone> std::fmt::Debug for CopyReader<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CopyReader")
            .field("snapshot", &self.snapshot)
            .field("trees", &self.trees)
            .finish_non_exhaustive()
    }
}

/// A tree to copy.
#[derive(Debug)]
enum Source {
    /// A versioned tree, read a piece at a time.
    Versioned(String, BTree),
    /// A tree that is not versioned, as it was when the copy began.
    Plain(CopyPiece),
}

/// Counts one copy as running until it drops.
struct Copying<'a, F: Fs + Clone>(Option<&'a Database<F>>);

impl<F: Fs + Clone> Drop for Copying<'_, F> {
    fn drop(&mut self) {
        if let Some(db) = self.0 {
            db.inner.state.borrow_mut().copying -= 1;
        }
    }
}

impl<F: Fs + Clone> Database<F> {
    /// Begins copying the database as it is now. Read the copy's records
    /// with [`CopyReader::next`]; transactions may run between and during
    /// the calls, and nothing they commit from here on is in the copy.
    ///
    /// Until the reader is dropped, a [rebuild](crate::VTree::rebuild) and
    /// a compaction fail with [`TxnError::Busy`], since both would change
    /// records under the reader's snapshot, and old versions of changed
    /// records are kept.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a tree is being rebuilt,
    /// [`TxnError::Retired`] after a compaction, and any storage error.
    pub async fn begin_copy(&self) -> Result<CopyReader<F>> {
        {
            let mut s = self.inner.state.borrow_mut();
            if s.retired {
                return Err(TxnError::Retired);
            }
            if s.rebuilding {
                return Err(TxnError::Busy("a tree is being rebuilt".into()));
            }
            s.copying += 1;
        }
        self.read_for_copy(Copying(Some(self))).await
    }

    /// The reader a compaction uses, once it retired the database, so
    /// nothing changes any more.
    pub(crate) async fn read_retired(&self) -> Result<CopyReader<F>> {
        self.inner.state.borrow_mut().copying += 1;
        self.read_for_copy(Copying(Some(self))).await
    }

    /// The reader of a copy that is already counted as running.
    async fn read_for_copy(&self, mut copying: Copying<'_, F>) -> Result<CopyReader<F>> {
        let snapshot = self.snapshot();
        let mut trees = VecDeque::new();
        for (name, root, versioned) in self.named_trees().await? {
            let tree = BTree::open(root);
            if versioned {
                trees.push_back(Source::Versioned(name, tree));
                continue;
            }
            trees.push_back(Source::Plain(plain_tree(self, name, tree).await?));
        }
        let backend = self.trees().buffers().backend();
        // From here on the reader counts the copy.
        copying.0 = None;
        Ok(CopyReader {
            db: self.clone(),
            snapshot,
            trees,
            next: None,
            ahead: None,
            seen: HashMap::new(),
            pages: backend.page_count(),
            database_id: backend.header().database_id,
            follows: false,
        })
    }

    /// Begins copying the database for a compaction beside which
    /// transactions go on. Read it like any copy
    /// ([`CopyReader::next`]), then read what changed meanwhile with
    /// [`CopyReader::changes`] as often as needed, and the rest with
    /// [`CopyReader::last_changes`]. Then [`use_copy`](Self::use_copy)
    /// makes the copy the database's files.
    ///
    /// # Errors
    /// As for [`begin_copy`](Self::begin_copy), and [`TxnError::Busy`]
    /// while another compaction is copying or a commit is on its way to
    /// the disk.
    pub async fn begin_compaction(&self) -> Result<CopyReader<F>> {
        if !self.commits_landed() {
            return Err(TxnError::Busy("a transaction is being committed".into()));
        }
        {
            let mut s = self.inner.state.borrow_mut();
            if s.changed.is_some() {
                return Err(TxnError::Busy("another compaction is running".into()));
            }
            if s.retired {
                return Err(TxnError::Retired);
            }
            if s.rebuilding {
                return Err(TxnError::Busy("a tree is being rebuilt".into()));
            }
            s.copying += 1;
            // From the moment of the reader's snapshot on, which is taken
            // before anything else runs.
            s.changed = Some(Vec::new());
        }
        let reader = self.read_for_copy(Copying(Some(self))).await;
        match reader {
            Ok(mut r) => {
                r.follows = true;
                Ok(r)
            }
            Err(e) => {
                self.inner.state.borrow_mut().changed = None;
                Err(e)
            }
        }
    }

    /// Whether a copy of the database is being read
    /// ([`begin_copy`](Self::begin_copy)).
    pub fn is_copying(&self) -> bool {
        self.inner.state.borrow().copying > 0
    }
}

impl<F: Fs + Clone> Drop for CopyReader<F> {
    fn drop(&mut self) {
        let mut s = self.db.inner.state.borrow_mut();
        s.copying -= 1;
        if self.follows {
            s.changed = None;
        }
    }
}

impl<F: Fs + Clone> CopyReader<F> {
    /// The ID of the database being copied, which its copy keeps.
    pub fn database_id(&self) -> [u8; 16] {
        self.database_id
    }

    /// Pages of the database's data file when the copy began.
    pub fn pages(&self) -> u64 {
        self.pages
    }

    /// Reads the next records, about `bytes` of keys and values, or `None`
    /// once every tree was read to its end. A small tree that is not
    /// versioned comes as one piece, whatever `bytes` says.
    ///
    /// # Errors
    /// Storage errors. The copy cannot go on after one.
    pub async fn next(&mut self, bytes: usize) -> Result<Option<CopyPiece>> {
        let (name, tree) = match self.trees.pop_front() {
            None => return Ok(None),
            Some(Source::Plain(piece)) => return Ok(Some(piece)),
            Some(Source::Versioned(name, tree)) => (name, tree),
        };
        let first = self.next.is_none();
        let from = self.next.take().unwrap_or_default();
        if first || self.ahead.as_ref().is_some_and(|a| from > *a) {
            self.ahead = tree
                .prefetch_from(self.db.trees(), &from, READ_AHEAD)
                .await?;
        }
        let mut records: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let mut size = 0;
        let mut last = true;
        tree.scan_owned(self.db.trees(), &from, None, |k, v| {
            size += k.len() + v.len();
            records.push((k, v));
            last = size < bytes;
            last
        })
        .await?;
        let mut piece = CopyPiece {
            tree: name.clone(),
            versioned: true,
            first,
            last,
            records: Vec::with_capacity(records.len()),
        };
        if !last {
            self.next = records.last().map(|(k, _)| {
                let mut k = k.clone();
                k.push(0);
                k
            });
        }
        for (key, stored) in records {
            if let Some(stored) = self.settled(stored).await? {
                piece.records.push((key, stored));
            }
        }
        if !last {
            self.trees.push_front(Source::Versioned(name, tree));
        }
        Ok(Some(piece))
    }

    /// How many changes were committed since the copy began and not read
    /// yet. A record changed twice counts twice.
    pub fn changes_left(&self) -> usize {
        let s = self.db.inner.state.borrow();
        s.changed.as_ref().map_or(0, Vec::len)
    }

    /// Reads records that changed since the copy began, for up to `limit`
    /// changes, as they are now. Apply every answer to the copy in order,
    /// after its pieces: a record that changes again comes again. Nothing
    /// comes while a commit is on its way to the disk, nor from a reader
    /// that [`begin_copy`](Database::begin_copy) made.
    ///
    /// # Errors
    /// Storage errors. The copy cannot go on after one.
    pub async fn changes(&mut self, limit: usize) -> Result<CopyChanges> {
        if !self.db.commits_landed() {
            return Ok(CopyChanges::default());
        }
        let snapshot = self.db.snapshot();
        let taken = {
            let mut s = self.db.inner.state.borrow_mut();
            match &mut s.changed {
                Some(c) if self.follows => c.split_off(c.len().saturating_sub(limit)),
                _ => Vec::new(),
            }
        };
        // The reader's own snapshot keeps the undo records from being
        // collected: they are of commits it does not see.
        let mut keys: BTreeMap<u64, BTreeSet<Vec<u8>>> = BTreeMap::new();
        for ptr in taken {
            let undo = self.db.read_undo(ptr).await?;
            keys.entry(undo.tree).or_default().insert(undo.key);
        }
        let mut out = CopyChanges::default();
        if keys.is_empty() {
            return Ok(out);
        }
        for (name, root, versioned) in self.db.named_trees().await? {
            let Some(keys) = keys.remove(&root.0) else {
                continue;
            };
            if !versioned {
                return Err(corrupt(format!("tree {name} has versions unexpectedly")));
            }
            let tree = VTree::new(BTree::open(root));
            let refs: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
            tree.prefetch(&self.db, &refs).await?;
            let mut records = Changed::new();
            for key in keys {
                let value = tree.get(&self.db, &snapshot, &key).await?.map(settled);
                out.bytes += bytes_of(&key, value.as_ref());
                records.insert(key, value);
            }
            out.records.insert(name, records);
        }
        if !keys.is_empty() {
            return Err(corrupt("a change is in a tree without a name"));
        }
        Ok(out)
    }

    /// Reads everything that changed and is not read yet, and the trees
    /// that are not versioned. From here on the database takes no
    /// transactions: finish the copy with these changes and call
    /// [`Database::use_copy`], or
    /// [`Database::go_on_without_copy`] to give the copy up.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a transaction or another copy runs; the
    /// copy may go on then, and ask again later. Storage errors.
    pub async fn last_changes(&mut self) -> Result<CopyChanges> {
        self.db.reap().await?;
        {
            let mut s = self.db.inner.state.borrow_mut();
            if s.retired {
                return Err(TxnError::Retired);
            }
            if !s.active.is_empty() {
                return Err(TxnError::Busy(format!(
                    "{} transactions are running",
                    s.active.len()
                )));
            }
            if s.copying > 1 {
                return Err(TxnError::Busy("a backup is copying the database".into()));
            }
            s.retired = true;
        }
        let mut out = self.changes(usize::MAX).await?;
        for (name, root, versioned) in self.db.named_trees().await? {
            if !versioned {
                out.plain
                    .push(plain_tree(&self.db, name, BTree::open(root)).await?);
            }
        }
        Ok(out)
    }

    /// What the copy stores for a record that is `stored` as given: its
    /// version of the copy's moment, settled, or `None` if it had none.
    async fn settled(&mut self, stored: Vec<u8>) -> Result<Option<Vec<u8>>> {
        let Some(writer) = Version::writer_of(&stored)? else {
            return Ok(Some(stored));
        };
        let sees = match self.seen.get(&writer) {
            Some(&s) => s,
            None => {
                let s = self.snapshot.sees(&self.db, writer).await?;
                if self.seen.len() >= WRITERS_REMEMBERED {
                    self.seen.clear();
                }
                self.seen.insert(writer, s);
                s
            }
        };
        if sees {
            return Ok(Version::settle(stored));
        }
        let v = resolve(&self.db, &self.snapshot, Version::decode_owned(stored)?).await?;
        Ok(v.map(settled))
    }
}

/// All of a tree that is not versioned.
async fn plain_tree<F: Fs + Clone>(
    db: &Database<F>,
    name: String,
    tree: BTree,
) -> Result<CopyPiece> {
    let mut records = Vec::new();
    tree.scan_owned(db.trees(), &[], None, |k, v| {
        records.push((k, v));
        true
    })
    .await?;
    Ok(CopyPiece {
        tree: name,
        versioned: false,
        first: true,
        last: true,
        records,
    })
}

/// `value` as a settled record stores it.
pub(crate) fn settled(value: Vec<u8>) -> Vec<u8> {
    Version {
        tombstone: false,
        writer: SETTLED,
        undo: 0,
        value,
    }
    .encode()
}

/// Writes the pieces a [`CopyReader`] read into a new database.
///
/// The copy may be opened only once [`finish`](Self::finish) returned: its
/// pages are written without a log until then, so a crash before leaves
/// files that must be deleted.
pub struct CopyWriter<F: Fs + Clone> {
    fs: F,
    copy: Database<F>,
    /// The tree being filled.
    load: Option<BulkLoad>,
    /// Changed pages the copy keeps in memory before it writes them.
    dirty: usize,
    stats: CompactStats,
}

impl<F: Fs + Clone> std::fmt::Debug for CopyWriter<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CopyWriter")
            .field("copy", &self.copy)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> CopyWriter<F> {
    /// Starts a copy in `target`, an existing empty directory, of the
    /// database with the given ID and number of pages.
    ///
    /// # Errors
    /// Storage errors. Delete what was written to `target`, now or after
    /// any later error.
    pub async fn create(
        fs: &F,
        target: &Path,
        database_id: [u8; 16],
        pages: u64,
        config: DbConfig,
    ) -> Result<Self> {
        let copy = Database::create(fs, target, database_id, config).await?;
        // The copy is not used before its final checkpoint, and a crash
        // before then discards it, so its pages need no log.
        copy.trees().stop_logging();
        Ok(Self {
            fs: fs.clone(),
            copy,
            load: None,
            dirty: config.buffer.capacity / 2,
            stats: CompactStats {
                pages_before: pages,
                ..CompactStats::default()
            },
        })
    }

    /// Writes `piece`. Pieces must come in the order they were read.
    ///
    /// # Errors
    /// Storage errors, or a piece out of order.
    pub async fn add(&mut self, piece: CopyPiece) -> Result<()> {
        self.add_mapped(piece, None).await
    }

    /// [`add`](Self::add), passing each record through `map` first.
    pub(crate) async fn add_mapped(
        &mut self,
        piece: CopyPiece,
        mut map: Option<&mut RecordMap<'_>>,
    ) -> Result<()> {
        let copy = &self.copy;
        if piece.first {
            let to = copy.named_tree(&piece.tree).await?;
            if piece.versioned {
                copy.mark_versioned(&piece.tree).await?;
            }
            self.load = Some(BulkLoad::new(copy.trees(), to).await?);
            self.stats.trees += 1;
        }
        let load = self
            .load
            .as_mut()
            .ok_or_else(|| corrupt("a piece of a copy came out of order"))?;
        for (key, stored) in piece.records {
            let stored = match map.as_deref_mut() {
                None => stored,
                Some(map) => {
                    let value = if piece.versioned {
                        Version::decode_owned(stored)?.value
                    } else {
                        stored
                    };
                    match map(&piece.tree, &key, value)? {
                        None => continue,
                        Some(v) if piece.versioned => settled(v),
                        Some(v) => v,
                    }
                }
            };
            load.push(copy.trees(), &key, &stored).await?;
            self.stats.records += 1;
        }
        write_back(copy, self.dirty).await?;
        if piece.last {
            if let Some(load) = self.load.take() {
                load.finish(copy.trees()).await?;
            }
        }
        Ok(())
    }

    /// Brings the copy up to date with `changes`, after every piece was
    /// written.
    ///
    /// # Errors
    /// Storage errors, or a tree that is not whole yet.
    pub async fn apply(&mut self, changes: CopyChanges) -> Result<()> {
        if self.load.is_some() {
            return Err(corrupt("changes came before the end of a copy"));
        }
        let copy = &self.copy;
        for (name, records) in changes.records {
            let tree = VTree::named(copy, &name).await?;
            change(copy, tree.tree(), &records, self.dirty).await?;
        }
        for piece in changes.plain {
            let tree = copy.named_tree(&piece.tree).await?;
            let mut old: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
            tree.scan_owned(copy.trees(), &[], None, |k, v| {
                old.insert(k, v);
                true
            })
            .await?;
            let mut changed = Changed::new();
            for (k, v) in piece.records {
                if old.remove(&k).as_ref() != Some(&v) {
                    changed.insert(k, Some(v));
                }
            }
            changed.extend(old.into_keys().map(|k| (k, None)));
            change(copy, tree, &changed, self.dirty).await?;
        }
        Ok(())
    }

    /// Writes everything so far to the disk, so that little is left for
    /// [`finish`](Self::finish) to do.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn write_out(&mut self) -> Result<()> {
        self.copy.checkpoint().await
    }

    /// Makes the copy durable and closes it. It is then a database that
    /// [`Database::open`] opens.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn finish(self) -> Result<CopyFiles> {
        let Self {
            fs,
            copy,
            load,
            mut stats,
            ..
        } = self;
        if load.is_some() {
            return Err(corrupt("a copy ended in the middle of a tree"));
        }
        copy.checkpoint().await?;
        copy.trees().buffers().backend().trim().await?;
        stats.pages_after = copy.trees().buffers().backend().page_count();
        let target = copy.dir().to_path_buf();
        let mut names = vec![DATA_FILE.to_owned()];
        names.extend(Wal::file_names(&fs, &target).await?);
        drop(copy);
        fs.sync_dir(&target)
            .await
            .map_err(|e| TxnError::Storage(e.into()))?;
        Ok(CopyFiles {
            stats,
            target,
            names,
        })
    }
}

/// Writes the changed pages of `copy` once there are `dirty` of them, in
/// runs of neighbours, several runs at once. A full cache evicts them one
/// page and one wait at a time, which made compacting the 1 GB dictionary
/// with a 128 MiB cache for the copy 15 s slower.
async fn write_back<F: Fs + Clone>(copy: &Database<F>, dirty: usize) -> Result<()> {
    let pages = copy.trees().buffers();
    if pages.dirty_pages() >= dirty {
        pages.flush_all().await?;
    }
    // New pages are still logged.
    copy.checkpoint_if_due(CHECKPOINT_LOG_BYTES).await?;
    Ok(())
}

/// Makes `tree` of `copy` hold `records`, in key order, and drops those
/// that are gone. Writes changed pages once there are `dirty` of them.
async fn change<F: Fs + Clone>(
    copy: &Database<F>,
    tree: BTree,
    records: &Changed,
    dirty: usize,
) -> Result<()> {
    let records: Vec<(&[u8], Option<&[u8]>)> = records
        .iter()
        .map(|(k, v)| (k.as_slice(), v.as_deref()))
        .collect();
    for records in records.chunks(RECORDS_AT_ONCE) {
        let keys: Vec<&[u8]> = records.iter().map(|&(k, _)| k).collect();
        tree.prefetch(copy.trees(), &keys).await?;
        let puts: Vec<(&[u8], &[u8])> =
            records.iter().filter_map(|&(k, v)| Some((k, v?))).collect();
        tree.put_sorted(copy.trees(), &puts).await?;
        for (key, value) in records {
            if value.is_none() {
                tree.delete(copy.trees(), key).await?;
            }
        }
        write_back(copy, dirty).await?;
    }
    Ok(())
}
