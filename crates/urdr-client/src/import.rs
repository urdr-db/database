//! Bulk import of files and folders (`urdr import`, P1-20).

use std::path::{Path, PathBuf};

use urdr_protocol::v1;

use crate::{Client, ClientError};

/// An import in [`Compaction::Auto`] mode asks the server to compact the
/// database at its end once it stored at least this much XML (decision
/// 78). Compacting copies the whole database, so it is worth it after a big
/// load, not after a few files added to a big database.
pub const COMPACT_AFTER_IMPORT_BYTES: u64 = 16 * 1024 * 1024;

/// Whether an import compacts the database at its end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Compaction {
    /// When it stored at least [`COMPACT_AFTER_IMPORT_BYTES`]. If the user
    /// may not compact the database, it is left as it is.
    #[default]
    Auto,
    /// Always; an error if the user may not.
    Always,
    /// Never.
    Never,
}

/// An import in [`Bulk::Auto`] mode defers the value index once the XML
/// files it is given hold at least this much (decision `bulk-import`).
/// Below it, keeping the index entry by entry costs less than building it
/// again from all the collection's documents.
pub const BULK_IMPORT_BYTES: u64 = 16 * 1024 * 1024;

/// Whether an import defers the value index of the collections it fills
/// and builds it at its end (decision `bulk-import`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Bulk {
    /// When the files to import hold at least [`BULK_IMPORT_BYTES`] of XML.
    #[default]
    Auto,
    /// Always.
    Always,
    /// Never: every document's value entries are written as it is stored.
    Never,
}

/// How an import runs. A [`Compaction`] alone converts into options with
/// the default [`Bulk`] mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// Whether to compact the database at the end.
    pub compaction: Compaction,
    /// Whether to defer the value index while storing.
    pub bulk: Bulk,
}

impl From<Compaction> for ImportOptions {
    fn from(compaction: Compaction) -> Self {
        Self {
            compaction,
            ..Self::default()
        }
    }
}

/// Bytes of the `.xml` files an import of `source` reads: the file itself,
/// or those in the folder and its sub-folders. Symbolic links and files
/// that cannot be read count nothing, as the import skips them.
fn xml_bytes(source: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(source) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    let mut total = 0;
    let mut pending = vec![source.to_owned()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => pending.push(path),
                Ok(t) if t.is_file() && import_kind(&path) == ImportKind::Xml => {
                    total += entry.metadata().map_or(0, |m| m.len());
                }
                _ => {}
            }
        }
    }
    total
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
    /// Files left out because [`import_kind`] skips them, and symbolic
    /// links, which are never followed.
    pub skipped: Vec<PathBuf>,
    /// Files and folders that could not be imported, and why. The import
    /// goes on after each of these.
    pub failed: Vec<(PathBuf, ClientError)>,
    /// Whether it deferred the value index of the collections it filled
    /// and built it at the end (bulk import mode).
    pub bulk: bool,
    /// Whether, in bulk import mode, the build at the end was left to the
    /// server because the user may not build it: that needs `manage` on
    /// the database. The server builds it once the database has been idle
    /// for five minutes, or when it next opens; queries give the same
    /// answers meanwhile, more slowly.
    pub build_left_to_server: bool,
    /// What the compaction at the end did, if one ran.
    pub compacted: Option<v1::DatabaseCompacted>,
}

/// An error that ends the import: the connection is unusable, rather than
/// one file or folder being refused.
/// Stores an import keeps unanswered: while the server stores one
/// document, the next is on its way and being parsed.
const IN_FLIGHT: usize = 2;

/// Stores sent and not answered yet: request ID, file and its size.
#[derive(Default)]
struct InFlight(Vec<(u32, PathBuf, u64)>);

fn ends_import(e: &ClientError) -> bool {
    match e {
        ClientError::Server(s) => s.fatal,
        ClientError::Config(_) => false,
        _ => true,
    }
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

impl Client {
    /// Imports `source` into `collection` of `database`.
    ///
    /// A file is stored as `collection/NAME`. A folder's files are stored
    /// the same way, and each sub-folder becomes a sub-collection of the
    /// same name, recursively. XML documents, schemas and stylesheets are
    /// stored as XML, XQuery and XPath files byte for byte (protocol 1.6),
    /// and other files and symbolic links are skipped ([`import_kind`],
    /// decision `folder-import`). A file named as the source is stored as
    /// XML unless its name says it is a query file. `collection` is created if it does not exist (its parent
    /// must), and so are the sub-collections. Documents that exist are
    /// replaced, so running an import again brings the database up to date
    /// with the folder.
    ///
    /// A file the server refuses (not well-formed, a name it does not
    /// accept, no permission) is listed in [`ImportReport::failed`] and the
    /// import goes on.
    ///
    /// Two documents are in flight at a time: the next one is sent, and
    /// parsed by the server, while the last one is stored.
    ///
    /// A big import stores its documents without value index entries and
    /// builds the value index once at its end ([`Bulk::Auto`], decision
    /// `bulk-import`); each document is visible as soon as it is stored,
    /// and queries in the collections give the same answers meanwhile,
    /// more slowly. Building the index needs `manage` on the database:
    /// without it the server builds it once the database has been idle
    /// ([`ImportReport::build_left_to_server`]). A big import also
    /// compacts the database at its end
    /// ([`Compaction::Auto`]). [`import_with`](Self::import_with) chooses
    /// otherwise.
    ///
    /// # Errors
    /// The connection failed, or `source` cannot be read at all.
    pub async fn import(
        &mut self,
        source: &Path,
        database: &str,
        collection: &str,
    ) -> Result<ImportReport, ClientError> {
        self.import_with(source, database, collection, ImportOptions::default())
            .await
    }

    /// [`import`](Self::import), in bulk import mode and with a compaction
    /// as `options` say. A [`Compaction`] alone chooses only the
    /// compaction.
    ///
    /// # Errors
    /// As for [`import`](Self::import), and the build of the value
    /// indexes or the compaction failed.
    pub async fn import_with(
        &mut self,
        source: &Path,
        database: &str,
        collection: &str,
        options: impl Into<ImportOptions>,
    ) -> Result<ImportReport, ClientError> {
        let ImportOptions { compaction, bulk } = options.into();
        let collection = collection.trim_matches('/');
        let meta = std::fs::symlink_metadata(source)
            .map_err(|e| ClientError::Config(format!("{}: {e}", source.display())))?;
        let mut report = ImportReport {
            bulk: match bulk {
                Bulk::Auto => xml_bytes(source) >= BULK_IMPORT_BYTES,
                Bulk::Always => true,
                Bulk::Never => false,
            },
            ..ImportReport::default()
        };
        if !self
            .ensure_collection(database, collection, &mut report)
            .await?
        {
            return Err(report.failed.pop().map_or(ClientError::Closed, |(_, e)| e));
        }
        if meta.is_dir() {
            self.import_folder(source, database, collection, &mut report)
                .await?;
        } else if meta.is_file() {
            let mut flight = InFlight::default();
            let kind = match import_kind(source) {
                ImportKind::Binary => ImportKind::Binary,
                _ => ImportKind::Xml,
            };
            self.import_file(source, kind, database, collection, &mut report, &mut flight)
                .await?;
            self.settle_all(&mut flight, &mut report).await?;
        } else {
            report.skipped.push(source.to_owned());
        }
        if report.bulk {
            match self.build_value_indexes(database, collection).await {
                Ok(()) => {}
                // Building needs `manage` on the database; an import that
                // chose bulk mode itself leaves the build to the server.
                Err(e) if bulk == Bulk::Auto && e.code() == Some("urdr:PERM0001") => {
                    report.build_left_to_server = true;
                }
                Err(e) => return Err(e),
            }
        }
        let compact = match compaction {
            Compaction::Auto => report.bytes >= COMPACT_AFTER_IMPORT_BYTES,
            Compaction::Always => true,
            Compaction::Never => false,
        };
        if compact {
            match self.compact_database(database).await {
                Ok(r) => report.compacted = Some(r),
                // Compacting needs `manage` on the database; an import
                // that was not asked to compact leaves that to a manager.
                Err(e) if compaction == Compaction::Auto && e.code() == Some("urdr:PERM0001") => {}
                Err(e) => return Err(e),
            }
        }
        Ok(report)
    }

    /// Creates `collection` unless it exists, and in bulk import mode
    /// defers its value index; false (with the error in `report`) if the
    /// server refused.
    async fn ensure_collection(
        &mut self,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<bool, ClientError> {
        let created = match self.create_collection(database, collection).await {
            Ok(()) => {
                report.collections += 1;
                Ok(())
            }
            Err(e) if e.code() == Some("urdr:RES0002") => Ok(()),
            Err(e) => Err(e),
        };
        let ready = match created {
            Ok(()) if report.bulk => self.defer_value_index(database, collection).await,
            other => other,
        };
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

    /// Sends `file` to be stored, and waits for answers until fewer than
    /// [`IN_FLIGHT`] stores are unanswered.
    async fn import_file(
        &mut self,
        file: &Path,
        kind: ImportKind,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
        flight: &mut InFlight,
    ) -> Result<(), ClientError> {
        let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
            report.failed.push((
                file.to_owned(),
                ClientError::Config("the file name is not valid UTF-8".into()),
            ));
            return Ok(());
        };
        let data = match std::fs::read(file) {
            Ok(d) => d,
            Err(e) => {
                report
                    .failed
                    .push((file.to_owned(), ClientError::Config(e.to_string())));
                return Ok(());
            }
        };
        // An older server would parse a query file as XML.
        if kind == ImportKind::Binary
            && let Err(e) = self.check_binary()
        {
            report.failed.push((file.to_owned(), e));
            return Ok(());
        }
        let path = format!("{collection}/{name}");
        match self
            .send_store(
                database,
                &path,
                v1::StoreMode::Upsert,
                &data,
                "",
                if kind == ImportKind::Binary {
                    v1::ResourceKind::Binary
                } else {
                    v1::ResourceKind::Xml
                },
                0,
            )
            .await
        {
            Ok(id) => flight.0.push((id, file.to_owned(), data.len() as u64)),
            Err(e) if ends_import(&e) => return Err(e),
            Err(e) => report.failed.push((file.to_owned(), e)),
        }
        while flight.0.len() >= IN_FLIGHT {
            self.settle_one(flight, report).await?;
        }
        Ok(())
    }

    /// Waits for the answer to one of the stores in flight and records it.
    async fn settle_one(
        &mut self,
        flight: &mut InFlight,
        report: &mut ImportReport,
    ) -> Result<(), ClientError> {
        let ids: Vec<u32> = flight.0.iter().map(|(id, ..)| *id).collect();
        let (id, outcome) = self.finish_any(&ids).await?;
        let Some(at) = flight.0.iter().position(|(i, ..)| *i == id) else {
            return Ok(());
        };
        let (_, file, bytes) = flight.0.remove(at);
        match outcome {
            Ok(()) => {
                report.stored += 1;
                report.bytes += bytes;
            }
            Err(e) if ends_import(&e) => return Err(e),
            Err(e) => report.failed.push((file, e)),
        }
        Ok(())
    }

    /// Waits for the answers to every store in flight. Other requests
    /// would skip their answers, so this comes before each of them.
    async fn settle_all(
        &mut self,
        flight: &mut InFlight,
        report: &mut ImportReport,
    ) -> Result<(), ClientError> {
        while !flight.0.is_empty() {
            self.settle_one(flight, report).await?;
        }
        Ok(())
    }

    async fn import_folder(
        &mut self,
        folder: &Path,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<(), ClientError> {
        // Folders to visit, with their collection; files of a folder are
        // stored before its sub-folders are entered, in name order.
        let mut pending = vec![(folder.to_owned(), collection.to_owned())];
        while let Some((folder, collection)) = pending.pop() {
            let mut entries =
                match std::fs::read_dir(&folder).and_then(|it| it.collect::<Result<Vec<_>, _>>()) {
                    Ok(e) => e,
                    Err(e) => {
                        report
                            .failed
                            .push((folder, ClientError::Config(e.to_string())));
                        continue;
                    }
                };
            entries.sort_by_key(std::fs::DirEntry::file_name);
            let mut folders = Vec::new();
            let mut flight = InFlight::default();
            for entry in entries {
                let path = entry.path();
                match entry.file_type() {
                    Ok(t) if t.is_dir() => folders.push(path),
                    Ok(t) if t.is_file() && import_kind(&path) != ImportKind::Skip => {
                        let kind = import_kind(&path);
                        self.import_file(&path, kind, database, &collection, report, &mut flight)
                            .await?;
                    }
                    Ok(_) => report.skipped.push(path),
                    Err(e) => report
                        .failed
                        .push((path, ClientError::Config(e.to_string()))),
                }
            }
            self.settle_all(&mut flight, report).await?;
            // Pushed in reverse, so they are visited in name order.
            for sub in folders.into_iter().rev() {
                let Some(name) = sub.file_name().and_then(|n| n.to_str()) else {
                    report.failed.push((
                        sub,
                        ClientError::Config("the folder name is not valid UTF-8".into()),
                    ));
                    continue;
                };
                let child = format!("{collection}/{name}");
                if self.ensure_collection(database, &child, report).await? {
                    pending.push((sub, child));
                }
            }
        }
        Ok(())
    }
}
