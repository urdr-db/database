//! Bulk import of files and folders into a session's database (P1-20).
//! `urdr import` does the same through a running server (decision 65).

use std::path::{Path, PathBuf};

use crate::bulk::Bulk;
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

/// Which files of a folder an import stores (decisions `folder-import`
/// and `import-all-files`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ImportFiles {
    /// XML documents, schemas, stylesheets and query files
    /// ([`import_kind`]); other files are skipped.
    #[default]
    Known,
    /// Those, and every other file byte for byte as a binary resource:
    /// images, PDFs, CSS and the like ([`import_kind_with`]). Hidden files
    /// and folders (names starting with `.`) and the `Thumbs.db` and
    /// `desktop.ini` files Windows leaves behind are still skipped.
    All,
}

/// How an import runs. A [`Compaction`] alone converts into options with
/// the default [`Bulk`] mode and [`ImportFiles::Known`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// Whether to compact the database at the end.
    pub compaction: Compaction,
    /// Whether to defer the value index of the collections it fills and
    /// build it at the end (decision `bulk-import`).
    pub bulk: Bulk,
    /// Which files of a folder to store.
    pub files: ImportFiles,
}

impl From<Compaction> for ImportOptions {
    fn from(compaction: Compaction) -> Self {
        Self {
            compaction,
            ..Self::default()
        }
    }
}

/// What an import did.
#[derive(Debug, Default)]
pub struct ImportReport {
    /// Documents stored.
    pub stored: usize,
    /// Bytes stored.
    pub bytes: u64,
    /// Collections created for folders (ones that existed are reused).
    pub collections: usize,
    /// Files left out because [`import_kind_with`] skips them, hidden
    /// folders in [`ImportFiles::All`] mode, eXist-db backup descriptors
    /// ([`is_exist_contents`]), and symbolic links, which are never
    /// followed.
    pub skipped: Vec<PathBuf>,
    /// Files and folders that could not be imported, and why. The import
    /// goes on after each of these.
    pub failed: Vec<(PathBuf, EngineError)>,
    /// Whether it deferred the value index of the collections it filled
    /// and built it at the end (bulk import mode).
    pub bulk: bool,
    /// What the compaction at the end did, if one ran.
    pub compacted: Option<CompactReport>,
}

fn io_error(path: &Path, e: &std::io::Error) -> EngineError {
    EngineError::new(ErrorCode::RES0001, format!("{}: {e}", path.display()))
}

/// Files an import stores as XML documents, by extension, case ignored:
/// XML documents, schemas (XSD, RELAX NG, Schematron) and XSLT stylesheets
/// (decision `folder-import`).
pub const IMPORT_XML_EXTENSIONS: &[&str] = &["xml", "xsd", "rng", "sch", "xsl", "xslt"];

/// Files an import stores byte for byte as binary resources, by extension,
/// case ignored: XQuery and XPath files (decisions `binary-store` and
/// `folder-import`).
pub const IMPORT_BINARY_EXTENSIONS: &[&str] = &["xq", "xqy", "xquery", "xql", "xqm", "xpath", "xp"];

/// How an import stores a file found in a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    /// As an XML document.
    Xml,
    /// Byte for byte, as a binary resource.
    Binary,
    /// Not at all: it is listed as skipped.
    Skip,
}

/// How an import stores a file found in a folder, by its name's extension:
/// see [`IMPORT_XML_EXTENSIONS`] and [`IMPORT_BINARY_EXTENSIONS`]. The
/// TypeScript client's `importKind` gives the same answers.
#[must_use]
pub fn import_kind(path: &Path) -> ImportKind {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return ImportKind::Skip;
    };
    if IMPORT_XML_EXTENSIONS
        .iter()
        .any(|x| x.eq_ignore_ascii_case(ext))
    {
        ImportKind::Xml
    } else if IMPORT_BINARY_EXTENSIONS
        .iter()
        .any(|x| x.eq_ignore_ascii_case(ext))
    {
        ImportKind::Binary
    } else {
        ImportKind::Skip
    }
}

/// How an import stores a file found in a folder, in `files` mode:
/// [`import_kind`] for [`ImportFiles::Known`]; for [`ImportFiles::All`]
/// the same, except that a file it skips is stored as binary unless it is
/// hidden (its name starts with `.`) or is `Thumbs.db` or `desktop.ini`.
/// The TypeScript client's `importKind` with `{ all: true }` gives the same
/// answers.
#[must_use]
pub fn import_kind_with(path: &Path, files: ImportFiles) -> ImportKind {
    match (import_kind(path), files) {
        (ImportKind::Skip, ImportFiles::All) => {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if is_hidden(name) || is_os_litter(name) {
                ImportKind::Skip
            } else {
                ImportKind::Binary
            }
        }
        (kind, _) => kind,
    }
}

/// Whether a file or folder name is hidden: it starts with `.`.
fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// Files Windows leaves in folders, never part of the content.
fn is_os_litter(name: &str) -> bool {
    ["Thumbs.db", "desktop.ini"]
        .iter()
        .any(|n| n.eq_ignore_ascii_case(name))
}

/// The namespace of eXist-db's backup descriptors.
const EXIST_NAMESPACE: &[u8] = b"http://exist.sourceforge.net/NS/exist";

/// Whether `path` is the descriptor eXist-db writes into each folder of a
/// backup: a file named `__contents__.xml` whose start names eXist-db's
/// namespace. It lists the collection's resources and permissions for
/// eXist-db's restore, and is not content, so a folder import skips it
/// (decision `import-all-files`).
#[must_use]
pub fn is_exist_contents(path: &Path) -> bool {
    use std::io::Read;
    if path.file_name().and_then(|n| n.to_str()) != Some("__contents__.xml") {
        return false;
    }
    let mut start = Vec::with_capacity(1024);
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    if file.take(1024).read_to_end(&mut start).is_err() {
        return false;
    }
    start
        .windows(EXIST_NAMESPACE.len())
        .any(|w| w == EXIST_NAMESPACE)
}

/// A storage failure ends the import; anything else is one file's problem.
fn ends_import(e: &EngineError) -> bool {
    e.code == ErrorCode::STOR0001
}

impl Session {
    /// Imports `source` into `collection` of `database`, as the session's
    /// user.
    ///
    /// A file is stored as `collection/NAME`. A folder's files are stored
    /// the same way, and each sub-folder becomes a sub-collection of the
    /// same name, recursively. XML documents, schemas and stylesheets are
    /// stored as XML, XQuery and XPath files byte for byte, and other
    /// files and symbolic links are skipped ([`import_kind`], decision
    /// `folder-import`); [`ImportFiles::All`] stores the other files byte
    /// for byte too. The `__contents__.xml` descriptors of an eXist-db
    /// backup are skipped ([`is_exist_contents`]). A file named as the
    /// source is stored as XML unless its name says it is a query file
    /// (or, with [`ImportFiles::All`], anything but an XML file).
    /// `collection` is created if it does not exist (its parent must), and
    /// so are the sub-collections. Documents that exist are
    /// replaced. A file that cannot be read or stored is listed in
    /// [`ImportReport::failed`] and the import goes on.
    ///
    /// The files are read by the embedding program, with its own access
    /// to the file system: this is for the host, not something to offer a
    /// remote user, whose file access goes through the query sandbox.
    ///
    /// A big import stores its documents without value index entries and
    /// builds the value index once at its end ([`Bulk::Auto`], decision
    /// `bulk-import`); each document is visible as soon as it is stored,
    /// and queries in the collections give the same answers meanwhile,
    /// more slowly. Building the index needs `manage` on the database:
    /// without it, a big import keeps the index entry by entry instead.
    /// A big import also compacts the database at its end
    /// ([`Compaction::Auto`]). [`import_with`](Self::import_with) chooses
    /// otherwise.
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
        self.import_with(source, database, collection, ImportOptions::default())
    }

    /// [`import`](Self::import), with the files, bulk import mode and
    /// compaction `options` say. A [`Compaction`] alone chooses only the
    /// compaction.
    ///
    /// # Errors
    /// As for [`import`](Self::import), and those of
    /// [`build_value_indexes`](Self::build_value_indexes) and
    /// [`compact_database`](Self::compact_database) when they run.
    pub fn import_with(
        &self,
        source: &Path,
        database: &str,
        collection: &str,
        options: impl Into<ImportOptions>,
    ) -> Result<ImportReport, EngineError> {
        let ImportOptions {
            compaction,
            bulk,
            files,
        } = options.into();
        let collection = collection.trim_matches('/');
        let meta = std::fs::symlink_metadata(source).map_err(|e| io_error(source, &e))?;
        let mut report = ImportReport {
            // Building the index at the end needs `manage` on the
            // database; without it an automatic choice keeps the index
            // entry by entry rather than leave it off until the database
            // is idle.
            bulk: bulk.applies(source)
                && (bulk == Bulk::Always
                    || self
                        .engine
                        .resources
                        .may_build_value_indexes(&self.user, database)),
            ..ImportReport::default()
        };
        if !self.ensure_collection(database, collection, &mut report)? {
            return Err(report.failed.pop().map(|(_, e)| e).unwrap_or_else(|| {
                EngineError::new(ErrorCode::RES0001, "collection not created")
            }));
        }
        if meta.is_dir() {
            self.import_folder(source, files, database, collection, &mut report)?;
        } else if meta.is_file() {
            let kind = match (import_kind(source), files) {
                (ImportKind::Xml, _) | (ImportKind::Skip, ImportFiles::Known) => ImportKind::Xml,
                _ => ImportKind::Binary,
            };
            self.import_file(source, kind, database, collection, &mut report)?;
        } else {
            report.skipped.push(source.to_owned());
        }
        if report.bulk {
            self.build_value_indexes(database, collection)?;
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
        let created = match self.create_collection(database, collection) {
            Ok(()) => {
                report.collections += 1;
                Ok(())
            }
            Err(e) if e.code == ErrorCode::RES0002 => Ok(()),
            Err(e) => Err(e),
        };
        // In bulk import mode, the collection's value index waits for the
        // end of the import.
        let ready = created.and_then(|()| {
            if report.bulk {
                self.defer_value_index(database, collection)?;
            }
            Ok(())
        });
        match ready {
            Ok(()) => Ok(true),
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
        kind: ImportKind,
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
        let path = format!("{collection}/{name}");
        let stored = if kind == ImportKind::Binary {
            self.store_binary(database, &path, StoreMode::Upsert, data)
        } else {
            self.store_document(database, &path, StoreMode::Upsert, data)
        };
        match stored {
            Ok(_) => {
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
        files: ImportFiles,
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
                let hidden =
                    files == ImportFiles::All && is_hidden(&entry.file_name().to_string_lossy());
                match entry.file_type() {
                    Ok(t) if t.is_dir() && !hidden => folders.push(path),
                    Ok(t)
                        if t.is_file()
                            && import_kind_with(&path, files) != ImportKind::Skip
                            && !is_exist_contents(&path) =>
                    {
                        let kind = import_kind_with(&path, files);
                        self.import_file(&path, kind, database, &collection, report)?;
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
