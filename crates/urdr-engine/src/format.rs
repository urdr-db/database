//! The data-format version of each database, and upgrading old ones
//! (decision `format-upgrade`, work package PR-01).
//!
//! The page format's major version (`urdr-storage-api`) says how pages
//! are laid out. What the records in them mean, how nodes, the catalog,
//! indexes and full-text postings are encoded, changes more often. Every
//! database therefore records one *data-format version* of its own, in
//! the versioned tree [`FORMAT_TREE`]: [`DATA_FORMAT_VERSION`] when it is
//! created, raised by each upgrade. Any change to how something is stored
//! raises [`DATA_FORMAT_VERSION`] and adds an [`UpgradeStep`] to
//! [`STEPS`].
//!
//! Opening a database of another version fails with `urdr:STOR0002`.
//! [`Engine::upgrade`](crate::Engine::upgrade), which `urdr upgrade`
//! runs, brings old databases up to date: for each, it first makes a
//! backup in the backups folder, then runs each step as a compaction
//! whose copy holds the step's changed records and the next version, and
//! swaps the copy in. A crash at any point leaves the database either as
//! it was before the step or as it is after it (decision 77's swap), and
//! the next run carries on from the version the database records.

use std::path::{Path, PathBuf};

use urdr_io::PoolFs;
use urdr_txn::{Database, DbConfig, TxnError, VTree};

use crate::backup::store_backup;
use crate::error::{EngineError, ErrorCode};
use crate::resources::{IO_THREADS, TEMP_PREFIX, io_error, storage_error};
use crate::worker::{COMPACT_DIR, block_on, copy_pages, db_config, remove_copy};
use crate::{BackupInfo, names};

/// The data-format version this build writes and reads.
///
/// Version 1 is the format of every database made before databases
/// recorded a version; such a database is taken to be version 1 and gets
/// the record when it is next opened.
pub const DATA_FORMAT_VERSION: u32 = 1;

/// The versioned tree holding the version, under [`VERSION_KEY`], as a
/// 4-byte little-endian number.
pub const FORMAT_TREE: &str = "urdr.format";

/// The key of the version in [`FORMAT_TREE`].
pub const VERSION_KEY: &[u8] = b"version";

/// What a database without a version record is.
const UNVERSIONED: u32 = 1;

/// What an [`UpgradeStep`] does to one record: given the record's tree
/// name, key and value, returns its new value, or `None` to leave it out.
pub type RecordStep = fn(tree: &str, key: &[u8], value: Vec<u8>) -> Result<Option<Vec<u8>>, String>;

/// One step of an upgrade: from data-format version `from` to `from + 1`.
#[derive(Clone, Copy)]
pub struct UpgradeStep {
    /// The version the step starts from.
    pub from: u32,
    /// Changes one record as the database is copied: given the record's
    /// tree name, key and value, returns its new value, or `None` to
    /// leave it out. Keys cannot change. An error stops the upgrade and
    /// leaves the database as it was before the step.
    pub map: RecordStep,
}

impl std::fmt::Debug for UpgradeStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpgradeStep")
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

/// The steps from each older version to the next. Empty while
/// [`DATA_FORMAT_VERSION`] is 1.
pub const STEPS: &[UpgradeStep] = &[];

/// What an upgrade did, or with `check` would do, to one database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeReport {
    /// The database.
    pub database: String,
    /// Its data-format version before.
    pub from: u32,
    /// Its data-format version after; equal to `from` if it was current.
    pub to: u32,
    /// The backup made before the first step, if one was made.
    pub backup: Option<BackupInfo>,
}

fn format_error(message: String) -> EngineError {
    EngineError::new(ErrorCode::STOR0002, message)
}

fn txn_err(dir: &Path, e: &TxnError) -> EngineError {
    storage_error(format!("database in {}: {e}", dir.display()))
}

/// The data-format version `db` records. A database without the record is
/// [`UNVERSIONED`], which is written down now.
pub(crate) async fn version_of(db: &Database<PoolFs>, dir: &Path) -> Result<u32, EngineError> {
    let tree = VTree::named(db, FORMAT_TREE)
        .await
        .map_err(|e| txn_err(dir, &e))?;
    let found = tree
        .get(db, &db.snapshot(), VERSION_KEY)
        .await
        .map_err(|e| txn_err(dir, &e))?;
    match found {
        Some(bytes) => {
            let bytes: [u8; 4] = bytes.as_slice().try_into().map_err(|_| {
                storage_error(format!(
                    "database in {}: its data-format version is not 4 bytes",
                    dir.display()
                ))
            })?;
            Ok(u32::from_le_bytes(bytes))
        }
        None => {
            record_version(db, dir, UNVERSIONED).await?;
            Ok(UNVERSIONED)
        }
    }
}

/// Records data-format version `version` in `db`.
pub(crate) async fn record_version(
    db: &Database<PoolFs>,
    dir: &Path,
    version: u32,
) -> Result<(), EngineError> {
    let tree = VTree::named(db, FORMAT_TREE)
        .await
        .map_err(|e| txn_err(dir, &e))?;
    let txn = db.begin().await.map_err(|e| txn_err(dir, &e))?;
    tree.put(&txn, VERSION_KEY, &version.to_le_bytes())
        .await
        .map_err(|e| txn_err(dir, &e))?;
    txn.commit().await.map_err(|e| txn_err(dir, &e))
}

/// `urdr:STOR0002` unless `version`, found in the database in `dir`, is
/// `current`.
pub(crate) fn check(version: u32, current: u32, dir: &Path) -> Result<(), EngineError> {
    if version > current {
        Err(format_error(format!(
            "the database in {} has data format {version}, written by a newer Urdr; this build reads format {current}",
            dir.display()
        )))
    } else if version < current {
        Err(format_error(format!(
            "the database in {} has data format {version}, older than this build's {current}; stop the server and run `urdr upgrade`, or start it with `urdr serve --upgrade`",
            dir.display()
        )))
    } else {
        Ok(())
    }
}

/// The database directories under `root` and their names, in name order.
fn database_dirs(root: &Path) -> Result<Vec<(String, PathBuf)>, EngineError> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(io_error("read", root, &e)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| io_error("read", root, &e))?;
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if file_name.starts_with(TEMP_PREFIX) {
            continue;
        }
        if let Some(name) = names::from_directory(&file_name) {
            out.push((name, entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

/// What [`upgrade`] works with.
pub(crate) struct Plan<'a> {
    /// The folder holding one directory per database.
    pub(crate) root: &'a Path,
    /// The backups folder; `None` makes no backups.
    pub(crate) backups: Option<&'a Path>,
    /// Bytes of pages each database keeps in memory.
    pub(crate) cache_pages: usize,
    /// Only report what would be done.
    pub(crate) check: bool,
    /// The steps that may run.
    pub(crate) steps: &'a [UpgradeStep],
    /// The version to reach.
    pub(crate) current: u32,
}

/// Upgrades every database under `plan.root`, one after another. Stops
/// at the first that fails; those before it stay upgraded.
pub(crate) fn upgrade(plan: &Plan<'_>) -> Result<Vec<UpgradeReport>, EngineError> {
    // Without the folder there is nothing to upgrade, nor to lock.
    let _lock = plan
        .root
        .is_dir()
        .then(|| crate::folder_lock::FolderLock::take(plan.root))
        .transpose()?;
    let fs = PoolFs::new(IO_THREADS)
        .map_err(|e| storage_error(format!("cannot start the I/O pool: {e}")))?;
    database_dirs(plan.root)?
        .into_iter()
        .map(|(name, dir)| upgrade_one(&fs, plan, &name, &dir))
        .collect()
}

fn open(fs: &PoolFs, dir: &Path, cache_pages: usize) -> Result<Database<PoolFs>, EngineError> {
    let db =
        block_on(Database::open(fs, dir, db_config(cache_pages))).map_err(|e| txn_err(dir, &e))?;
    // Opening finished any swap, so what is left of a copy is not needed.
    remove_copy(dir)?;
    Ok(db)
}

fn upgrade_one(
    fs: &PoolFs,
    plan: &Plan<'_>,
    name: &str,
    dir: &Path,
) -> Result<UpgradeReport, EngineError> {
    let mut db = open(fs, dir, plan.cache_pages)?;
    let from = block_on(version_of(&db, dir))?;
    let mut report = UpgradeReport {
        database: name.to_owned(),
        from,
        to: from,
        backup: None,
    };
    if from > plan.current {
        return Err(format_error(format!(
            "the database {name} has data format {from}, written by a newer Urdr; this build reads format {}",
            plan.current
        )));
    }
    if from == plan.current {
        return Ok(report);
    }
    // Every step must exist before anything changes.
    let steps = (from..plan.current)
        .map(|v| {
            plan.steps.iter().find(|s| s.from == v).ok_or_else(|| {
                format_error(format!(
                    "this build cannot upgrade data format {v}; upgrade with an earlier Urdr first"
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if plan.check {
        report.to = plan.current;
        return Ok(report);
    }
    if let Some(backups) = plan.backups {
        let parent = backups.join(names::directory(name)?);
        let made = store_backup(&parent, name, false, |into| {
            block_on(db.backup_into(fs, into, DbConfig::default()))
                .map(|stats| stats.records)
                .map_err(|e| txn_err(dir, &e))
        })?;
        report.backup = Some(made);
    }
    for step in steps {
        let to = step.from + 1;
        let target = dir.join(COMPACT_DIR);
        remove_copy(dir)?;
        std::fs::create_dir(&target).map_err(|e| io_error("create", &target, &e))?;
        let mut map = |tree: &str, key: &[u8], value: Vec<u8>| {
            if tree == FORMAT_TREE && key == VERSION_KEY {
                return Ok(Some(to.to_le_bytes().to_vec()));
            }
            (step.map)(tree, key, value).map_err(|m| {
                TxnError::Corrupt(format!(
                    "upgrading from data format {}: {tree}: {m}",
                    step.from
                ))
            })
        };
        let copied = block_on(db.compact_into_mapped(
            fs,
            &target,
            db_config(copy_pages(plan.cache_pages)),
            &mut map,
        ));
        if let Err(e) = copied {
            let _ = remove_copy(dir);
            return Err(txn_err(dir, &e));
        }
        // Every file must be closed before the copy's files replace them.
        drop(db);
        db = open(fs, dir, plan.cache_pages)?;
        let now = block_on(version_of(&db, dir))?;
        if now != to {
            return Err(storage_error(format!(
                "database in {}: after the upgrade to data format {to} it records {now}",
                dir.display()
            )));
        }
        report.to = to;
    }
    // A checkpoint shortens recovery at the next open.
    let _ = block_on(db.checkpoint());
    Ok(report)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn versions_other_than_the_current_one_are_refused() {
        let dir = Path::new("/d");
        assert!(check(3, 3, dir).is_ok());
        let old = check(2, 3, dir).unwrap_err();
        assert_eq!(old.code, ErrorCode::STOR0002);
        assert!(old.message.contains("urdr upgrade"), "{}", old.message);
        let new = check(4, 3, dir).unwrap_err();
        assert_eq!(new.code, ErrorCode::STOR0002);
        assert!(new.message.contains("newer"), "{}", new.message);
    }

    #[test]
    fn every_older_version_has_a_step() {
        let first = 1;
        for v in first..DATA_FORMAT_VERSION {
            assert!(STEPS.iter().any(|s| s.from == v), "no step from {v}");
        }
        assert!(STEPS.iter().all(|s| s.from < DATA_FORMAT_VERSION));
    }
}
