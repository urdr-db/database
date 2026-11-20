//! Bulk import of files and folders into a session's database (P1-20).
//! `urdr import` does the same through a running server (decision 65).

use std::path::{Path, PathBuf};

use crate::{CompactReport, EngineError, ErrorCode, Session, StoreMode};

/// An import in [`Compaction::Auto`] mode compacts the database at its end
/// once it stored at least this much XML (decision `compaction-schedule`). Compacting copies
/// the whole database, so it is worth it after a big load, not after a few
/// files added to a big database.
pub const COMPACT_AFTER_IMPORT_BYTES: u64 = 16 * 1024 * 1024;

/// Whether an import compacts the database at its end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Compaction {
    /// When it stored at least [`COMPACT_AFTER_IMPORT_BYTES`] and the user
    /// may compact the database.
    #[default]
    Auto,
    /// Always; an error if the user may not.
    Always,
    /// Never.
    Never,
}

/// What an import did.
#[derive(Debug, Default)]
pub struct ImportReport {
    /// Documents stored.
    pub stored: usize,
    /// Bytes of XML stored.
    pub bytes: u64,
    /// Collections created for folders (ones that existed are reused).
    pub collections: usize,
    /// Files left out because their names do not end in `.xml`, and
    /// symbolic links, which are never followed.
    pub skipped: Vec<PathBuf>,
    /// Files and folders that could not be imported, and why. The import
    /// goes on after each of these.
    pub failed: Vec<(PathBuf, EngineError)>,
    /// What the compaction at the end did, if one ran.
    pub compacted: Option<CompactReport>,
}

fn io_error(path: &Path, e: &std::io::Error) -> EngineError {
    EngineError::new(ErrorCode::RES0001, format!("{}: {e}", path.display()))
}

fn is_xml(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
}

/// A storage failure ends the import; anything else is one file's problem.
fn ends_import(e: &EngineError) -> bool {
    e.code == ErrorCode::STOR0001
}

impl Session {
    /// Imports `source` into `collection` of `database`, as the session's
    /// user.
    ///
    /// A file is stored as `collection/NAME`. A folder's `.xml` files are
    /// stored the same way, and each sub-folder becomes a sub-collection
    /// of the same name, recursively; other files and symbolic links are
    /// skipped. `collection` is created if it does not exist (its parent
    /// must), and so are the sub-collections. Documents that exist are
    /// replaced. A file that cannot be read or stored is listed in
    /// [`ImportReport::failed`] and the import goes on.
    ///
    /// The files are read by the embedding program, with its own access
    /// to the file system: this is for the host, not something to offer a
    /// remote user, whose file access goes through the query sandbox.
    ///
    /// A big import compacts the database at its end ([`Compaction::Auto`]);
    /// [`import_with`](Self::import_with) chooses otherwise.
    ///
    /// # Errors
    /// `source` cannot be read at all, `collection` cannot be created, or
    /// the storage failed.
    pub fn import(
        &self,
        source: &Path,
        database: &str,
        collection: &str,
    ) -> Result<ImportReport, EngineError> {
        self.import_with(source, database, collection, Compaction::Auto)
    }

    /// [`import`](Self::import), then a compaction as `compaction` says.
    ///
    /// # Errors
    /// As for [`import`](Self::import), and those of
    /// [`compact_database`](Self::compact_database) when it runs.
    pub fn import_with(
        &self,
        source: &Path,
        database: &str,
        collection: &str,
        compaction: Compaction,
    ) -> Result<ImportReport, EngineError> {
        let collection = collection.trim_matches('/');
        let meta = std::fs::symlink_metadata(source).map_err(|e| io_error(source, &e))?;
        let mut report = ImportReport::default();
        if !self.ensure_collection(database, collection, &mut report)? {
            return Err(report.failed.pop().map(|(_, e)| e).unwrap_or_else(|| {
                EngineError::new(ErrorCode::RES0001, "collection not created")
            }));
        }
        if meta.is_dir() {
            self.import_folder(source, database, collection, &mut report)?;
        } else if meta.is_file() {
            self.import_file(source, database, collection, &mut report)?;
        } else {
            report.skipped.push(source.to_owned());
        }
        let compact = match compaction {
            Compaction::Auto => {
                report.bytes >= COMPACT_AFTER_IMPORT_BYTES
                    && self.engine.resources.may_compact(&self.user, database)
            }
            Compaction::Always => true,
            Compaction::Never => false,
        };
        if compact {
            report.compacted = Some(self.compact_database(database)?);
        }
        Ok(report)
    }

    fn ensure_collection(
        &self,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<bool, EngineError> {
        match self.create_collection(database, collection) {
            Ok(()) => {
                report.collections += 1;
                Ok(true)
            }
            Err(e) if e.code == ErrorCode::RES0002 => Ok(true),
            Err(e) if ends_import(&e) => Err(e),
            Err(e) => {
                report
                    .failed
                    .push((PathBuf::from(format!("{database}/{collection}")), e));
                Ok(false)
            }
        }
    }

    fn import_file(
        &self,
        file: &Path,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<(), EngineError> {
        let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
            report.failed.push((
                file.to_owned(),
                EngineError::new(ErrorCode::RES0003, "the file name is not valid UTF-8"),
            ));
            return Ok(());
        };
        let data = match std::fs::read(file) {
            Ok(d) => d,
            Err(e) => {
                report.failed.push((file.to_owned(), io_error(file, &e)));
                return Ok(());
            }
        };
        let bytes = data.len() as u64;
        match self.store_document(
            database,
            &format!("{collection}/{name}"),
            StoreMode::Upsert,
            data,
        ) {
            Ok(()) => {
                report.stored += 1;
                report.bytes += bytes;
            }
            Err(e) if ends_import(&e) => return Err(e),
            Err(e) => report.failed.push((file.to_owned(), e)),
        }
        Ok(())
    }

    fn import_folder(
        &self,
        folder: &Path,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<(), EngineError> {
        let mut pending = vec![(folder.to_owned(), collection.to_owned())];
        while let Some((folder, collection)) = pending.pop() {
            let mut entries =
                match std::fs::read_dir(&folder).and_then(|it| it.collect::<Result<Vec<_>, _>>()) {
                    Ok(e) => e,
                    Err(e) => {
                        let err = io_error(&folder, &e);
                        report.failed.push((folder, err));
                        continue;
                    }
                };
            entries.sort_by_key(std::fs::DirEntry::file_name);
            let mut folders = Vec::new();
            for entry in entries {
                let path = entry.path();
                match entry.file_type() {
                    Ok(t) if t.is_dir() => folders.push(path),
                    Ok(t) if t.is_file() && is_xml(&path) => {
                        self.import_file(&path, database, &collection, report)?;
                    }
                    Ok(_) => report.skipped.push(path),
                    Err(e) => {
                        let err = io_error(&path, &e);
                        report.failed.push((path, err));
                    }
                }
            }
            for sub in folders.into_iter().rev() {
                let Some(name) = sub.file_name().and_then(|n| n.to_str()) else {
                    report.failed.push((
                        sub,
                        EngineError::new(ErrorCode::RES0003, "the folder name is not valid UTF-8"),
                    ));
                    continue;
                };
                let child = format!("{collection}/{name}");
                if self.ensure_collection(database, &child, report)? {
                    pending.push((sub, child));
                }
            }
        }
        Ok(())
    }
}
