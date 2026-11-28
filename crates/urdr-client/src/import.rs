//! Bulk import of files and folders (`urdr import`, P1-20).

use std::path::{Path, PathBuf};

use urdr_protocol::v1;

use crate::export::{Manifest, ManifestIndexes, read_manifest};
use crate::{Client, ClientError};

/// `a/b` from `a` and `b`, or `b` alone when `a` is empty.
fn join(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_owned()
    } else {
        format!("{a}/{b}")
    }
}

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
    /// Whether to defer the value index while storing.
    pub bulk: Bulk,
    /// Which files of a folder to store.
    pub files: ImportFiles,
    /// For an export's folder: leave out the index settings its manifest
    /// lists, rather than declaring them again.
    pub skip_indexes: bool,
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
    /// Files left out because [`import_kind_with`] skips them, hidden
    /// folders in [`ImportFiles::All`] mode, eXist-db backup descriptors
    /// ([`is_exist_contents`]), and symbolic links, which are never
    /// followed.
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
    /// Full-text and range indexes declared from an export's manifest.
    /// One the collection had already, declared the same, is not counted.
    pub indexes: usize,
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

impl Client {
    /// Imports `source` into `collection` of `database`.
    ///
    /// A file is stored as `collection/NAME`. A folder's files are stored
    /// the same way, and each sub-folder becomes a sub-collection of the
    /// same name, recursively. XML documents, schemas and stylesheets are
    /// stored as XML, XQuery and XPath files byte for byte (protocol 1.6),
    /// and other files and symbolic links are skipped ([`import_kind`],
    /// decision `folder-import`); [`ImportFiles::All`] stores the other
    /// files byte for byte too. The `__contents__.xml` descriptors of an
    /// eXist-db backup are skipped ([`is_exist_contents`]). A file named as
    /// the source is stored as XML unless its name says it is a query file
    /// (or, with [`ImportFiles::All`], anything but an XML file).
    /// `collection` is created if it does not exist (its parent must), and
    /// so are the sub-collections. An empty `collection` is the database's
    /// top level: a folder's sub-folders become top-level collections, and
    /// files directly in the folder fail, as a database holds documents
    /// only inside collections. Documents that exist are
    /// replaced, so running an import again brings the database up to date
    /// with the folder.
    ///
    /// A folder an export wrote ([`Client::export`]) is imported as its
    /// manifest ([`MANIFEST_NAME`](crate::MANIFEST_NAME)) lists it: each
    /// collection and resource under its stored name and as the kind it
    /// was, whatever its file is called, and only what the manifest lists.
    /// A manifest from a newer build, or one naming files outside the
    /// folder, ends the import before anything is stored.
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
    /// The connection failed, `source` cannot be read at all, or it holds
    /// an export manifest this build cannot read.
    pub async fn import(
        &mut self,
        source: &Path,
        database: &str,
        collection: &str,
    ) -> Result<ImportReport, ClientError> {
        self.import_with(source, database, collection, ImportOptions::default())
            .await
    }

    /// [`import`](Self::import), with the files, bulk import mode and
    /// compaction `options` say. A [`Compaction`] alone chooses only the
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
        let ImportOptions {
            compaction,
            bulk,
            files,
            skip_indexes,
        } = options.into();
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
        // An empty collection is the database's top level, which holds
        // collections only: a folder's sub-folders become top-level
        // collections, and its files cannot be stored.
        if collection.is_empty() {
            // A missing database ends the import here, as it does below
            // for a collection.
            self.list_collection(database, "").await?;
        } else if !self
            .ensure_collection(database, collection, &mut report)
            .await?
        {
            return Err(report.failed.pop().map_or(ClientError::Closed, |(_, e)| e));
        }
        let manifest = if meta.is_dir() {
            read_manifest(source)?
        } else {
            None
        };
        // Index settings to declare once the documents are stored.
        let mut declare = Vec::new();
        if let Some(manifest) = manifest {
            if !skip_indexes {
                declare = self
                    .indexes_to_declare(&manifest, database, collection)
                    .await?;
            }
            self.import_export(source, &manifest, database, collection, &mut report)
                .await?;
        } else if meta.is_dir() {
            self.import_folder(source, files, database, collection, &mut report)
                .await?;
        } else if meta.is_file() {
            let mut flight = InFlight::default();
            let kind = match (import_kind(source), files) {
                (ImportKind::Xml, _) | (ImportKind::Skip, ImportFiles::Known) => ImportKind::Xml,
                _ => ImportKind::Binary,
            };
            self.import_file(source, kind, database, collection, &mut report, &mut flight)
                .await?;
            self.settle_all(&mut flight, &mut report).await?;
        } else {
            report.skipped.push(source.to_owned());
        }
        // The build covers the whole database, but names a collection the
        // import filled: at the top level, the first top-level one.
        let build_in = match (report.bulk, collection.is_empty()) {
            (false, _) => None,
            (true, false) => Some(collection.to_owned()),
            (true, true) => self
                .list_collection(database, "")
                .await?
                .collections
                .into_iter()
                .next(),
        };
        if let Some(build_in) = build_in {
            match self.build_value_indexes(database, &build_in).await {
                Ok(()) => {}
                // Building needs `manage` on the database; an import that
                // chose bulk mode itself leaves the build to the server.
                Err(e) if bulk == Bulk::Auto && e.code() == Some("urdr:PERM0001") => {
                    report.build_left_to_server = true;
                }
                Err(e) => return Err(e),
            }
        }
        self.declare_indexes(database, declare, &mut report).await?;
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
        let path = join(collection, name);
        self.import_file_as(file, kind, database, &path, report, flight)
            .await
    }

    /// Sends `file` to be stored as `path`, and waits for answers until
    /// fewer than [`IN_FLIGHT`] stores are unanswered.
    async fn import_file_as(
        &mut self,
        file: &Path,
        kind: ImportKind,
        database: &str,
        path: &str,
        report: &mut ImportReport,
        flight: &mut InFlight,
    ) -> Result<(), ClientError> {
        // A database holds documents only inside collections.
        if !path.contains('/') {
            report.failed.push((
                file.to_owned(),
                ClientError::Config(
                    "a document must be stored in a collection; name one to import into".into(),
                ),
            ));
            return Ok(());
        }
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
        match self
            .send_store(
                database,
                path,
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

    /// Imports the export in `folder` as its `manifest` lists it: each
    /// collection and resource under its stored name, each resource as the
    /// kind it was, whatever its file is called (decision `xml-export`).
    /// Files the manifest does not list are left out.
    async fn import_export(
        &mut self,
        folder: &Path,
        manifest: &Manifest,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<(), ClientError> {
        let on_disk = |file: &str| {
            file.split('/')
                .fold(folder.to_owned(), |p, part| p.join(part))
        };
        // Collections whose creation failed, so nothing is stored in them.
        let mut refused: Vec<String> = Vec::new();
        let inside = |path: &str, refused: &[String]| {
            refused.iter().any(|r| {
                path.strip_prefix(r.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        };
        for c in &manifest.collections {
            if inside(&c.path, &refused) {
                refused.push(c.path.clone());
                continue;
            }
            let target = join(collection, &c.path);
            if !self.ensure_collection(database, &target, report).await? {
                refused.push(c.path.clone());
            }
        }
        let mut flight = InFlight::default();
        for r in &manifest.resources {
            if inside(&r.path, &refused) {
                report.skipped.push(on_disk(&r.file));
                continue;
            }
            let kind = if r.binary {
                ImportKind::Binary
            } else {
                ImportKind::Xml
            };
            let target = join(collection, &r.path);
            self.import_file_as(
                &on_disk(&r.file),
                kind,
                database,
                &target,
                report,
                &mut flight,
            )
            .await?;
        }
        self.settle_all(&mut flight, report).await
    }

    /// The index settings of `manifest` to declare in `collection` of
    /// `database`: each with its target collection, less the indexes the
    /// target has already, declared the same.
    ///
    /// # Errors
    /// The target has an index of a name the manifest lists, declared
    /// otherwise: checked before anything is stored, so nothing is half
    /// imported.
    async fn indexes_to_declare(
        &mut self,
        manifest: &Manifest,
        database: &str,
        collection: &str,
    ) -> Result<Vec<(String, ManifestIndexes)>, ClientError> {
        if manifest.indexes.is_empty() {
            return Ok(Vec::new());
        }
        let existing = self.list_indexes(database, "").await?;
        let mut out = Vec::new();
        for wanted in &manifest.indexes {
            let target = if wanted.collection.is_empty() {
                collection.to_owned()
            } else {
                join(collection, &wanted.collection)
            };
            let mut wanted = wanted.clone();
            if let Some(has) = existing.iter().find(|c| c.collection == target) {
                let differs = |what: &str, name: &str| {
                    ClientError::Config(format!(
                        "{database}/{target} has a {what} index {name:?} already, declared \
                         otherwise than in the export, so nothing was imported. Drop that \
                         index, import somewhere else, or leave the export's index settings \
                         out (`urdr import --no-indexes`)"
                    ))
                };
                for f in &has.full_text {
                    match wanted.full_text.iter().position(|w| w.name == f.name) {
                        Some(at) if wanted.full_text[at] == *f => {
                            wanted.full_text.remove(at);
                        }
                        Some(_) => return Err(differs("full-text", &f.name)),
                        None => {}
                    }
                }
                for r in &has.range {
                    match wanted.range.iter().position(|w| w.name == r.name) {
                        Some(at) if wanted.range[at] == *r => {
                            wanted.range.remove(at);
                        }
                        Some(_) => return Err(differs("range", &r.name)),
                        None => {}
                    }
                }
            }
            out.push((target, wanted));
        }
        Ok(out)
    }

    /// Declares the index settings [`indexes_to_declare`](Self::indexes_to_declare)
    /// gave: the value index turned off where the export had it off, and
    /// the full-text and range indexes, each built for the stored
    /// documents. One the server refuses (no `manage` on the collection, a
    /// collection that was not imported) is listed in
    /// [`ImportReport::failed`].
    async fn declare_indexes(
        &mut self,
        database: &str,
        declare: Vec<(String, ManifestIndexes)>,
        report: &mut ImportReport,
    ) -> Result<(), ClientError> {
        let place =
            |target: &str, what: &str| PathBuf::from(format!("{database}/{target} ({what})"));
        for (target, i) in declare {
            // The database's top level holds collections only.
            if target.is_empty() {
                report.failed.push((
                    place("", "indexes"),
                    ClientError::Config(
                        "the top level of a database has no indexes; import into a collection"
                            .into(),
                    ),
                ));
                continue;
            }
            let mut outcomes = Vec::new();
            if !i.value_index {
                let r = self.set_value_index(database, &target, false).await;
                outcomes.push(("value index off".to_owned(), r, false));
            }
            for f in i.full_text {
                let name = format!("full-text index {}", f.name);
                let r = self
                    .create_fulltext_index(v1::CreateFullTextIndex {
                        database: database.into(),
                        collection: target.clone(),
                        name: f.name,
                        units: f.units,
                        inline: f.inline,
                        replace_inline: f.replace_inline,
                        skip: f.skip,
                        language: f.language,
                        no_latin_rules: f.no_latin_rules,
                        lemmas: f.lemmas,
                    })
                    .await;
                outcomes.push((name, r, true));
            }
            for r in i.range {
                let name = format!("range index {}", r.name);
                let done = self
                    .create_range_index(v1::CreateRangeIndex {
                        database: database.into(),
                        collection: target.clone(),
                        name: r.name,
                        target: r.target,
                        fields: r.fields,
                    })
                    .await;
                outcomes.push((name, done, true));
            }
            for (what, outcome, counted) in outcomes {
                match outcome {
                    Ok(()) => report.indexes += usize::from(counted),
                    Err(e) if ends_import(&e) => return Err(e),
                    Err(e) => report.failed.push((place(&target, &what), e)),
                }
            }
        }
        Ok(())
    }

    async fn import_folder(
        &mut self,
        folder: &Path,
        files: ImportFiles,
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
                let child = join(&collection, name);
                if self.ensure_collection(database, &child, report).await? {
                    pending.push((sub, child));
                }
            }
        }
        Ok(())
    }
}
