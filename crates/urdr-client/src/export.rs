//! Export of a database or a collection as plain files (`urdr export`,
//! work package PR-04, decision `xml-export`).
//!
//! An export is the reverse of an import: every XML document becomes an
//! `.xml` file, exactly as stored, every binary resource a file with its
//! bytes, and every collection a folder. A manifest, [`MANIFEST_NAME`],
//! written last, lists what was exported, with the stored name and the
//! kind of each file, so that an import of the folder gives back the same
//! names and kinds, whatever the file names had to become on disk.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use urdr_protocol::{LIST_IN_TRANSACTION_MINOR, TRANSACTIONS_MINOR};

use crate::{Client, ClientError, Listing, v1};

/// The manifest an export writes into its folder, last, so that a folder
/// with a manifest holds a finished export.
pub const MANIFEST_NAME: &str = "urdr-export.json";

/// What the manifest's `format` field holds.
pub const MANIFEST_FORMAT: &str = "urdr-export";

/// The manifest version this build writes and reads.
pub const MANIFEST_VERSION: u64 = 1;

/// Longest file or folder name written, in bytes: most file systems take
/// 255.
const MAX_FILE_NAME: usize = 255;

/// Device names Windows reserves in every folder, whatever the case or
/// extension.
const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9", "conin$",
    "conout$",
];

/// Whether a byte of a stored name is written as `%XX` in a file name:
/// `%` itself, control characters, and what Windows does not take in
/// file names (`\ : * ? " < > |`).
fn escaped_byte(b: u8) -> bool {
    b < 0x20 || b == 0x7f || b"%\\:*?\"<>|".contains(&b)
}

/// The file or folder name an export writes for the stored name `name`
/// (one segment), and the TypeScript client's `exportFileName` gives the
/// same answer. Most names stay as they are. These bytes become `%XX`:
/// `%`, control characters and `\ : * ? " < > |`; so do a leading `.`
/// (which would hide the file), a trailing `.` or space (which Windows
/// drops), the first letter of a name Windows reserves (`con`, `nul.xml`,
/// `com1`), and the first letter of a name starting with
/// [`MANIFEST_NAME`] at the top of an export (`top`), which keeps the
/// manifest's name, and the name it is written under first, free. A name longer than 255 bytes is cut to fit; such
/// names are made unique as they are written. The manifest records the
/// stored name of every file, so nothing has to be decoded.
#[must_use]
pub fn export_file_name(name: &str, top: bool) -> String {
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    let first_escaped = WINDOWS_RESERVED.contains(&stem.as_str())
        || (top && name.to_ascii_lowercase().starts_with(MANIFEST_NAME));
    let last = name.len().saturating_sub(1);
    let mut out = String::with_capacity(name.len());
    for (i, c) in name.char_indices() {
        let edge_dot = c == '.' && (i == 0 || i == last);
        let trailing_space = c == ' ' && i == last;
        let escape = (i == 0 && first_escaped)
            || edge_dot
            || trailing_space
            || (c.is_ascii() && escaped_byte(c as u8));
        if escape {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `name` cut so that it and `suffix` fit in [`MAX_FILE_NAME`] bytes,
/// without splitting a character or a `%XX` escape.
fn shortened(name: &str, suffix: &str) -> String {
    let room = MAX_FILE_NAME - suffix.len();
    let mut cut = 0;
    let mut chars = name.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let len = if c == '%' { 3 } else { c.len_utf8() };
        if i + len > room {
            break;
        }
        cut = i + len;
        if c == '%' {
            // Skip the two hex digits of the escape.
            chars.next();
            chars.next();
        }
    }
    format!("{}{suffix}", &name[..cut])
}

/// What an export did.
#[derive(Debug, Default)]
pub struct ExportReport {
    /// The folder written.
    pub folder: PathBuf,
    /// XML documents written.
    pub documents: usize,
    /// Binary resources written.
    pub binaries: usize,
    /// Folders written for collections, the exported one not counted.
    pub collections: usize,
    /// Bytes written, the manifest not counted.
    pub bytes: u64,
    /// Whether everything was read as it was at one moment: the server
    /// listed and read in one transaction (protocol 1.18). False with an
    /// older server, which lists what is committed at each step.
    pub one_moment: bool,
    /// Collections and resources whose folder or file name differs from
    /// their stored name ([`export_file_name`]): the stored path and the
    /// folder or file written, both relative to the export.
    pub renamed: Vec<(String, String)>,
    /// Resources listed but gone when they were read, which happens only
    /// without [`one_moment`](Self::one_moment).
    pub missed: Vec<String>,
    /// Full-text and range indexes the manifest declares, for an import
    /// to declare again.
    pub indexes: usize,
}

/// One resource in the manifest.
struct Entry {
    path: String,
    file: String,
    kind: &'static str,
    size: u64,
}

/// An error about the folder being written.
fn disk(path: &Path, e: &std::io::Error) -> ClientError {
    ClientError::Config(format!("{}: {e}", path.display()))
}

/// The error for a name that the file system already has: two stored
/// names that differ only in case, or in Unicode form, on a file system
/// that does not tell them apart.
fn clash(stored: &str, file: &Path) -> ClientError {
    ClientError::Config(format!(
        "{stored}: {} exists already, written for another name. This file system takes \
         names that differ only in case, or in how accents are written, as one name, so \
         the export stopped. Export to a disk that tells them apart (most Linux file \
         systems do), or rename one of the two",
        file.display()
    ))
}

/// The current time in UTC, as `2026-11-28T11:45:00Z`.
fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    #[allow(clippy::cast_possible_wrap)] // Days since 1970 fit in i64.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Makes `folder` ready: created if missing, and refused unless empty,
/// so an export never mixes with other files or overwrites any.
fn prepare(folder: &Path) -> Result<(), ClientError> {
    match std::fs::read_dir(folder) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(ClientError::Config(format!(
                    "{}: the folder is not empty; export into a new or empty folder",
                    folder.display()
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(folder).map_err(|e| disk(folder, &e))
        }
        Err(e) => Err(disk(folder, &e)),
    }
}

/// Writes `data` into a new file `path`; [`clash`] if it exists.
fn write_new(path: &Path, stored: &str, data: &[u8]) -> Result<(), ClientError> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                clash(stored, path)
            } else {
                disk(path, &e)
            }
        })?;
    file.write_all(data).map_err(|e| disk(path, &e))
}

/// A collection or resource name in a folder: its file name, made unique
/// with a `%~N` ending when it had to be cut ([`export_file_name`]).
struct Names {
    cut: usize,
}

impl Names {
    fn file(&mut self, folder: &Path, name: &str, top: bool) -> String {
        let full = export_file_name(name, top);
        if full.len() <= MAX_FILE_NAME {
            return full;
        }
        // `%~` never comes out of escaping, so a cut name cannot equal
        // another name; the number keeps cut names apart.
        loop {
            self.cut += 1;
            let candidate = shortened(&full, &format!("%~{}", self.cut));
            if !folder.join(&candidate).exists() {
                return candidate;
            }
        }
    }
}

impl Client {
    /// Exports `collection` of `database`, or the whole database for an
    /// empty `collection`, into `folder` (decision `xml-export`).
    ///
    /// `folder` is created if missing and must be empty. Each collection
    /// becomes a folder of the same name and each XML document a file with
    /// its bytes exactly as stored (`RetrieveDocument`), each binary
    /// resource a file with its bytes; a collection's own folder is
    /// `folder` itself, as an import of `folder` into a collection
    /// expects. Names files cannot hold are written another way
    /// ([`export_file_name`]). Last, [`MANIFEST_NAME`] lists every
    /// collection and resource with its stored name and kind, so
    /// [`Client::import`] of `folder` gives back the same names and kinds.
    ///
    /// Everything is read in one transaction, so the export shows the
    /// database as it was when it began, whatever is stored meanwhile
    /// (protocol 1.18). An older server lists what is committed at each
    /// step, and [`ExportReport::one_moment`] says so. While the export
    /// runs, the database cannot be compacted or backed up. Only what the
    /// user may read is exported.
    ///
    /// # Errors
    /// The connection failed, the server refused (a missing database or
    /// collection, no read access), a file could not be written, or two
    /// stored names are one file name on this file system (see
    /// [`export_file_name`]). The export stops at the first error, and
    /// writes no manifest then.
    pub async fn export(
        &mut self,
        database: &str,
        collection: &str,
        folder: &Path,
    ) -> Result<ExportReport, ClientError> {
        let collection = collection.trim_matches('/').to_owned();
        if self.minor() < TRANSACTIONS_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot export: it needs protocol 1.{TRANSACTIONS_MINOR}"
            )));
        }
        prepare(folder)?;
        let one_moment = self.minor() >= LIST_IN_TRANSACTION_MINOR;
        let server = self.welcome.server_version.clone();
        // The index declarations, read just before the transaction begins:
        // listing them is not a step of one.
        let indexes = exported_indexes(self.list_indexes(database, "").await?, &collection);
        let tx = self.begin(database).await?;
        let txn = tx.id();
        let mut report = ExportReport {
            folder: folder.to_owned(),
            one_moment,
            indexes: indexes
                .iter()
                .map(|i| i.full_text.len() + i.range.len())
                .sum(),
            ..ExportReport::default()
        };
        let mut collections = Vec::new();
        let mut entries = Vec::new();
        let walked = tx
            .client
            .export_walk(
                database,
                &collection,
                folder,
                if one_moment { txn } else { 0 },
                txn,
                (&mut report, &mut collections, &mut entries),
            )
            .await;
        // The transaction only read; ending it lets compaction and backups
        // run again.
        let ended = tx.rollback().await;
        walked?;
        ended?;
        let manifest = json!({
            "format": MANIFEST_FORMAT,
            "version": MANIFEST_VERSION,
            "database": database,
            "collection": collection,
            "taken": utc_now(),
            "server": server,
            "one_moment": one_moment,
            "collections": collections
                .iter()
                .map(|(path, file)| json!({ "path": path, "file": file }))
                .collect::<Vec<Value>>(),
            "resources": entries
                .iter()
                .map(|e| json!({
                    "path": e.path,
                    "file": e.file,
                    "kind": e.kind,
                    "size": e.size,
                }))
                .collect::<Vec<Value>>(),
            "indexes": indexes.iter().map(indexes_json).collect::<Vec<Value>>(),
        });
        let text = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| ClientError::Config(format!("the manifest: {e}")))?;
        // Written under another name first, so a manifest is whole when
        // it is there.
        let part = folder.join(format!("{MANIFEST_NAME}.part"));
        let done = folder.join(MANIFEST_NAME);
        let write = || -> std::io::Result<()> {
            let mut f = std::fs::File::create(&part)?;
            f.write_all(&text)?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            std::fs::rename(&part, &done)
        };
        write().map_err(|e| disk(&done, &e))?;
        Ok(report)
    }

    /// Writes the collections and resources from `collection` down,
    /// listing in transaction `list_txn` (0: as committed) and reading in
    /// `read_txn`.
    async fn export_walk(
        &mut self,
        database: &str,
        collection: &str,
        folder: &Path,
        list_txn: u64,
        read_txn: u64,
        out: (
            &mut ExportReport,
            &mut Vec<(String, String)>,
            &mut Vec<Entry>,
        ),
    ) -> Result<(), ClientError> {
        let (report, collections, entries) = out;
        // Collections to visit: the stored path, the path relative to the
        // export, and the folder relative to it ("" for the top).
        let mut pending = vec![(collection.to_owned(), String::new(), String::new())];
        while let Some((stored, relative, file)) = pending.pop() {
            let Listing {
                collections: children,
                resources,
            } = self.list_collection_in(database, &stored, list_txn).await?;
            let here = if file.is_empty() {
                folder.to_owned()
            } else {
                folder.join(&file)
            };
            let top = relative.is_empty();
            let mut names = Names { cut: 0 };
            for r in resources {
                let path = join(&relative, &r.name);
                let name = names.file(&here, &r.name, top);
                let file_path = join(&file, &name);
                let got = match self
                    .retrieve_in(database, &format!("{stored}/{}", r.name), read_txn)
                    .await
                {
                    Ok(got) => got,
                    // Deleted since it was listed: only when listing and
                    // reading are not one moment.
                    Err(e) if list_txn == 0 && e.code() == Some("urdr:RES0001") => {
                        report.missed.push(path);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                write_new(&here.join(&name), &path, &got.data)?;
                let binary = got.kind == v1::ResourceKind::Binary;
                if binary {
                    report.binaries += 1;
                } else {
                    report.documents += 1;
                }
                report.bytes += got.data.len() as u64;
                if name != r.name {
                    report.renamed.push((path.clone(), file_path.clone()));
                }
                entries.push(Entry {
                    path,
                    file: file_path,
                    kind: if binary { "binary" } else { "xml" },
                    size: got.data.len() as u64,
                });
            }
            // Pushed in reverse, so they are visited in name order, each
            // collection before those inside it.
            let mut subs = Vec::new();
            for child in children {
                let name = child.rsplit('/').next().unwrap_or(&child).to_owned();
                let path = join(&relative, &name);
                let dir_name = names.file(&here, &name, top);
                let dir = here.join(&dir_name);
                std::fs::create_dir(&dir).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        clash(&path, &dir)
                    } else {
                        disk(&dir, &e)
                    }
                })?;
                report.collections += 1;
                let dir_file = join(&file, &dir_name);
                if dir_name != name {
                    report.renamed.push((path.clone(), dir_file.clone()));
                }
                collections.push((path.clone(), dir_file.clone()));
                subs.push((child, path, dir_file));
            }
            pending.extend(subs.into_iter().rev());
        }
        Ok(())
    }
}

/// `a/b` from `a` and `b`, or `b` alone when `a` is empty.
fn join(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.to_owned()
    } else {
        format!("{a}/{b}")
    }
}

/// A collection or resource an export's manifest lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    /// Its stored path, relative to the exported collection.
    pub path: String,
    /// Its file or folder, relative to the export's folder, with `/`
    /// between the parts.
    pub file: String,
    /// For a resource, whether it is a binary resource rather than an XML
    /// document.
    pub binary: bool,
}

/// The index settings of one collection in an export's manifest: those
/// that differ from a new collection's, so an import can declare them
/// again.
#[derive(Clone, Debug, PartialEq)]
pub struct ManifestIndexes {
    /// The collection's stored path, relative to the exported collection:
    /// empty for the exported collection itself.
    pub collection: String,
    /// Whether it keeps a value index; false when it was turned off.
    pub value_index: bool,
    /// Its full-text indexes, as `ListIndexes` gave them.
    pub full_text: Vec<v1::FullTextIndexInfo>,
    /// Its declared range indexes, as `ListIndexes` gave them.
    pub range: Vec<v1::RangeIndexInfo>,
}

/// What an export's manifest lists, as an import reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    /// The database exported.
    pub database: String,
    /// The collection exported, empty for the whole database.
    pub collection: String,
    /// The collections, each before those inside it.
    pub collections: Vec<ManifestEntry>,
    /// The resources.
    pub resources: Vec<ManifestEntry>,
    /// The collections' index settings, where they differ from a new
    /// collection's: in path order.
    pub indexes: Vec<ManifestIndexes>,
}

/// The index settings of `collection` and the collections inside it
/// (all of them for an empty `collection`), as the manifest keeps them:
/// paths relative to `collection`, and only collections with a full-text
/// or range index, or with the value index turned off.
fn exported_indexes(all: Vec<v1::CollectionIndexes>, collection: &str) -> Vec<ManifestIndexes> {
    all.into_iter()
        .filter_map(|c| {
            let relative = if collection.is_empty() {
                c.collection.clone()
            } else if c.collection == collection {
                String::new()
            } else {
                c.collection
                    .strip_prefix(collection)?
                    .strip_prefix('/')?
                    .to_owned()
            };
            let plain = c.value_index && c.full_text.is_empty() && c.range.is_empty();
            (!plain).then_some(ManifestIndexes {
                collection: relative,
                value_index: c.value_index,
                full_text: c.full_text,
                range: c.range,
            })
        })
        .collect()
}

/// The name a range key type has in a manifest: `date` for
/// `RANGE_KEY_TYPE_DATE`.
fn key_type_name(t: i32) -> String {
    v1::RangeKeyType::try_from(t)
        .unwrap_or(v1::RangeKeyType::Unspecified)
        .as_str_name()
        .trim_start_matches("RANGE_KEY_TYPE_")
        .to_ascii_lowercase()
}

/// One collection's index settings as the manifest writes them.
fn indexes_json(i: &ManifestIndexes) -> Value {
    json!({
        "collection": i.collection,
        "value_index": i.value_index,
        "full_text": i.full_text.iter().map(|f| json!({
            "name": f.name,
            "units": f.units,
            "inline": f.inline,
            "replace_inline": f.replace_inline,
            "skip": f.skip,
            "language": f.language,
            "no_latin_rules": f.no_latin_rules,
            "lemmas": f.lemmas,
        })).collect::<Vec<Value>>(),
        "range": i.range.iter().map(|r| json!({
            "name": r.name,
            "target": r.target,
            "fields": r.fields.iter().map(|k| json!({
                "expr": k.expr,
                "type": key_type_name(k.r#type),
                "collation": k.collation,
            })).collect::<Vec<Value>>(),
        })).collect::<Vec<Value>>(),
    })
}

/// One collection's index settings from a manifest; `None` if a part is
/// missing or of the wrong type.
fn indexes_from_json(v: &Value) -> Option<ManifestIndexes> {
    let text = |v: &Value, key: &str| v[key].as_str().map(str::to_owned);
    let texts = |v: &Value, key: &str| -> Option<Vec<String>> {
        match &v[key] {
            Value::Null => Some(Vec::new()),
            Value::Array(a) => a.iter().map(|s| s.as_str().map(str::to_owned)).collect(),
            _ => None,
        }
    };
    let flag = |v: &Value, key: &str| match &v[key] {
        Value::Null => Some(false),
        b => b.as_bool(),
    };
    let list = |v: &Value, key: &str| match &v[key] {
        Value::Null => Some(Vec::new()),
        Value::Array(a) => Some(a.clone()),
        _ => None,
    };
    let full_text = list(v, "full_text")?
        .iter()
        .map(|f| {
            Some(v1::FullTextIndexInfo {
                name: text(f, "name")?,
                units: texts(f, "units")?,
                inline: texts(f, "inline")?,
                replace_inline: flag(f, "replace_inline")?,
                skip: texts(f, "skip")?,
                language: text(f, "language").unwrap_or_default(),
                no_latin_rules: flag(f, "no_latin_rules")?,
                lemmas: flag(f, "lemmas")?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let range = list(v, "range")?
        .iter()
        .map(|r| {
            let fields = list(r, "fields")?
                .iter()
                .map(|k| {
                    let name = format!("RANGE_KEY_TYPE_{}", text(k, "type")?.to_ascii_uppercase());
                    let t = v1::RangeKeyType::from_str_name(&name)?;
                    Some(v1::RangeKeyField {
                        expr: text(k, "expr")?,
                        r#type: t as i32,
                        collation: text(k, "collation").unwrap_or_default(),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(v1::RangeIndexInfo {
                name: text(r, "name")?,
                target: text(r, "target")?,
                fields,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(ManifestIndexes {
        collection: text(v, "collection")?,
        value_index: match &v["value_index"] {
            Value::Null => true,
            b => b.as_bool()?,
        },
        full_text,
        range,
    })
}

/// A stored path from a manifest: parts separated by `/`, none empty, `.`
/// or `..`. The server checks the rest of the name.
fn stored_relative(path: &str) -> bool {
    !path.is_empty()
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

/// A file path from a manifest: a [`stored_relative`] path with no `\`
/// or `:` in it, which [`export_file_name`] never writes, so that it stays
/// inside the export's folder on every system.
fn safe_relative(path: &str) -> bool {
    stored_relative(path) && !path.contains(['\\', ':'])
}

/// The manifest in `folder`, if it has one ([`MANIFEST_NAME`]): `None`
/// without one, or when that file is not an export's manifest (not JSON,
/// or no `"format": "urdr-export"`); an error if it is one this build
/// cannot read.
///
/// # Errors
/// The manifest cannot be read, is not an export manifest of version
/// [`MANIFEST_VERSION`], or names a file outside the folder.
pub fn read_manifest(folder: &Path) -> Result<Option<Manifest>, ClientError> {
    let path = folder.join(MANIFEST_NAME);
    let text = match std::fs::read(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(disk(&path, &e)),
    };
    let bad = |why: &str| ClientError::Config(format!("{}: {why}", path.display()));
    // A file of that name that is not an export's manifest is someone's
    // own file: the folder is imported as any other.
    let Ok(v) = serde_json::from_slice::<Value>(&text) else {
        return Ok(None);
    };
    if v["format"] != MANIFEST_FORMAT {
        return Ok(None);
    }
    if v["version"].as_u64() != Some(MANIFEST_VERSION) {
        return Err(bad(&format!(
            "written by a newer build (manifest version {}); this build reads version \
             {MANIFEST_VERSION}",
            v["version"]
        )));
    }
    let text_of = |e: &Value, key: &str| e[key].as_str().map(str::to_owned);
    let mut manifest = Manifest {
        database: text_of(&v, "database").unwrap_or_default(),
        collection: text_of(&v, "collection").unwrap_or_default(),
        ..Manifest::default()
    };
    let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
    for e in list("collections") {
        let (Some(path), Some(file)) = (text_of(&e, "path"), text_of(&e, "file")) else {
            return Err(bad("a collection without its path or file"));
        };
        if !stored_relative(&path) || !safe_relative(&file) {
            return Err(bad(&format!(
                "collection {path:?} in {file:?} is not inside the export"
            )));
        }
        manifest.collections.push(ManifestEntry {
            path,
            file,
            binary: false,
        });
    }
    for e in list("resources") {
        let (Some(path), Some(file)) = (text_of(&e, "path"), text_of(&e, "file")) else {
            return Err(bad("a resource without its path or file"));
        };
        if !stored_relative(&path) || !safe_relative(&file) {
            return Err(bad(&format!(
                "resource {path:?} in {file:?} is not inside the export"
            )));
        }
        let binary = match e["kind"].as_str() {
            Some("xml") => false,
            Some("binary") => true,
            _ => return Err(bad(&format!("resource {path:?} has no kind xml or binary"))),
        };
        manifest
            .resources
            .push(ManifestEntry { path, file, binary });
    }
    for e in list("indexes") {
        let Some(i) = indexes_from_json(&e) else {
            return Err(bad(&format!("the index settings {e} are not complete")));
        };
        if !i.collection.is_empty() && !stored_relative(&i.collection) {
            return Err(bad(&format!(
                "indexes of {:?}, which is not inside the export",
                i.collection
            )));
        }
        manifest.indexes.push(i);
    }
    Ok(Some(manifest))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn file_names() {
        for (name, top, file) in [
            ("a.xml", false, "a.xml"),
            ("Dopis 12.xml", false, "Dopis 12.xml"),
            ("vše.xml", false, "vše.xml"),
            ("a:b?.xml", false, "a%3Ab%3F.xml"),
            ("100%.xml", false, "100%25.xml"),
            ("back\\slash", false, "back%5Cslash"),
            (".hidden.xml", false, "%2Ehidden.xml"),
            ("end.", false, "end%2E"),
            ("end ", false, "end%20"),
            ("con", false, "%63on"),
            ("NUL.xml", false, "%4EUL.xml"),
            ("console.xml", false, "console.xml"),
            ("urdr-export.json", true, "%75rdr-export.json"),
            ("urdr-export.json", false, "urdr-export.json"),
            ("urdr-export.json.part", true, "%75rdr-export.json.part"),
            ("urdr-export.xml", true, "urdr-export.xml"),
            ("Urdr-Export.JSON", true, "%55rdr-Export.JSON"),
            ("tab\there", false, "tab%09here"),
        ] {
            assert_eq!(export_file_name(name, top), file, "{name:?}");
        }
    }

    #[test]
    fn long_names_are_cut_whole() {
        let name = format!("{}{}", "é".repeat(120), ":".repeat(10));
        let full = export_file_name(&name, false);
        assert!(full.len() > MAX_FILE_NAME);
        let cut = shortened(&full, "%~1");
        assert!(cut.len() <= MAX_FILE_NAME, "{}", cut.len());
        assert!(cut.ends_with("%~1"));
        // No escape or character is split.
        let body = cut.strip_suffix("%~1").unwrap();
        assert!(full.starts_with(body));
        let tail = &full[body.len()..];
        assert!(tail.starts_with('%') || tail.starts_with('é'), "{tail}");
    }

    #[test]
    fn a_name_the_file_system_has_already_stops_the_export() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("A.xml");
        write_new(&path, "c/A.xml", b"<a/>").unwrap();
        // As a case-insensitive file system answers for `a.xml`.
        let e = write_new(&path, "c/a.xml", b"<other/>").unwrap_err();
        assert!(e.to_string().contains("c/a.xml"), "{e}");
        assert!(e.to_string().contains("exists already"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"<a/>");
    }

    #[test]
    fn manifests_from_newer_builds_or_elsewhere_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_manifest(dir.path()).unwrap(), None);
        let write = |text: &str| std::fs::write(dir.path().join(MANIFEST_NAME), text).unwrap();
        write(r#"{"format": "urdr-export", "version": 2}"#);
        assert!(
            read_manifest(dir.path())
                .unwrap_err()
                .to_string()
                .contains("newer build")
        );
        // Someone's own file of that name.
        write(r#"{"name": "a package"}"#);
        assert_eq!(read_manifest(dir.path()).unwrap(), None);
        write("not json");
        assert_eq!(read_manifest(dir.path()).unwrap(), None);
        write(
            r#"{"format": "urdr-export", "version": 1, "collections": [],
                "resources": [{"path": "c/a.xml", "file": "../../etc/passwd", "kind": "xml"}]}"#,
        );
        assert!(
            read_manifest(dir.path())
                .unwrap_err()
                .to_string()
                .contains("not inside")
        );
        write(
            r#"{"format": "urdr-export", "version": 1, "database": "d", "collection": "",
                "collections": [{"path": "c", "file": "c"}],
                "resources": [{"path": "c/a:b", "file": "c/a%3Ab", "kind": "binary"}]}"#,
        );
        let m = read_manifest(dir.path()).unwrap().unwrap();
        assert_eq!(m.resources[0].path, "c/a:b");
        assert!(m.resources[0].binary);
    }

    #[test]
    fn index_settings_read_back_as_written() {
        let all = vec![
            v1::CollectionIndexes {
                collection: "d".into(),
                value_index: true,
                ..v1::CollectionIndexes::default()
            },
            v1::CollectionIndexes {
                collection: "d/e".into(),
                value_index: false,
                full_text: vec![v1::FullTextIndexInfo {
                    name: "w".into(),
                    units: vec!["//p".into()],
                    inline: vec!["hi".into()],
                    replace_inline: true,
                    skip: vec!["note".into()],
                    language: "la".into(),
                    no_latin_rules: true,
                    lemmas: true,
                }],
                range: vec![v1::RangeIndexInfo {
                    name: "r".into(),
                    target: "//e/@when".into(),
                    fields: vec![v1::RangeKeyField {
                        expr: ".".into(),
                        r#type: v1::RangeKeyType::DateTime.into(),
                        collation: String::new(),
                    }],
                }],
                ..v1::CollectionIndexes::default()
            },
            v1::CollectionIndexes {
                collection: "dx".into(),
                value_index: false,
                ..v1::CollectionIndexes::default()
            },
        ];
        // Only `d` and what is inside it, and only what a new collection
        // would not have.
        let kept = exported_indexes(all.clone(), "d");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].collection, "e");
        let json = indexes_json(&kept[0]);
        assert_eq!(json["range"][0]["fields"][0]["type"], "date_time");
        assert_eq!(indexes_from_json(&json).as_ref(), Some(&kept[0]));
        assert_eq!(exported_indexes(all, "").len(), 2);
        // A part missing or of the wrong type.
        let mut broken = json.clone();
        broken["range"][0]["fields"][0]["type"] = json!("colour");
        assert_eq!(indexes_from_json(&broken), None);
        broken = json;
        broken["full_text"][0]["units"] = json!("//p");
        assert_eq!(indexes_from_json(&broken), None);
        assert_eq!(indexes_from_json(&json!({})), None);
    }

    #[test]
    fn manifests_without_index_settings_have_none() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(MANIFEST_NAME),
            r#"{"format": "urdr-export", "version": 1, "collections": [], "resources": []}"#,
        )
        .unwrap();
        assert!(
            read_manifest(dir.path())
                .unwrap()
                .unwrap()
                .indexes
                .is_empty()
        );
        std::fs::write(
            dir.path().join(MANIFEST_NAME),
            r#"{"format": "urdr-export", "version": 1,
                "indexes": [{"collection": "../up", "full_text": [], "range": []}]}"#,
        )
        .unwrap();
        let e = read_manifest(dir.path()).unwrap_err();
        assert!(e.to_string().contains("not inside"), "{e}");
    }

    #[test]
    fn dates() {
        let now = utc_now();
        assert_eq!(now.len(), 20, "{now}");
        assert!(now.starts_with("20") && now.ends_with('Z'), "{now}");
    }

    #[test]
    fn manifests_stay_inside_their_folder() {
        for ok in ["a", "a/b.xml", "a b/c%3A.xml"] {
            assert!(safe_relative(ok), "{ok}");
        }
        for bad in ["", "/a", "a/", "a//b", "../a", "a/./b", "C:/a", "a\\..\\b"] {
            assert!(!safe_relative(bad), "{bad}");
        }
        assert!(stored_relative("a:b/c?.xml"));
        assert!(!stored_relative("a/../b"));
    }
}
