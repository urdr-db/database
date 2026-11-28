//! The documents, collections and text resources a test environment
//! makes available to `fn:doc`, `fn:collection` and `fn:unparsed-text`.
//!
//! Besides what the environment lists, any file inside the test suite is
//! available by its `file:` URI, as relative URIs resolve against the
//! test set's location. Nothing outside the suite directory is read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use urdr_xdm::{Item, NodeHandle, SentItem, SentNode};
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::{Tree, parse_tree};
use urdr_xq_exec::{AvailableDocuments, DynamicError};
use urdr_xq_plan::Span;

/// A text resource the environment declares.
#[derive(Debug, Clone)]
pub struct TextResource {
    /// The file.
    pub file: PathBuf,
    /// The declared encoding, which takes precedence over the query's.
    pub encoding: Option<String>,
}

/// What one test can read.
#[derive(Debug, Default)]
pub struct Available {
    /// The suite directory: files outside it are never read.
    pub root: PathBuf,
    /// Documents by URI, in the form that crosses threads: every thread
    /// of a test's query reads them.
    pub documents: HashMap<String, SentNode>,
    /// Collections by URI; `None` is the default collection. A collection
    /// built by a query may hold any items, not only documents. In the
    /// form that crosses threads, as `documents` are.
    pub collections: HashMap<Option<String>, Vec<SentItem>>,
    /// Text resources by URI.
    pub resources: HashMap<String, TextResource>,
    /// Suite files parsed through `fn:doc`, so the same URI gives the
    /// same node.
    pub parsed: Mutex<HashMap<PathBuf, Arc<Tree>>>,
    /// For XSLT: the stylesheet's whitespace stripping rules, applied to
    /// every document read through `fn:doc`.
    pub space: Option<Arc<urdr_xslt::SpaceRules>>,
    /// The suite file behind each environment source's URI, for reading
    /// a source as a stylesheet module (`fn:transform`).
    pub files: HashMap<String, PathBuf>,
    /// For XSLT: the environment sources the catalog says are validated
    /// and that are not valid, by URI, with why. Reading one fails as
    /// strict validation does (`XTTE1510`).
    pub invalid: HashMap<String, String>,
}

fn error(code: &'static str, message: String) -> DynamicError {
    DynamicError::w3c(code, message, Span::default())
}

/// The `file:` URI of a path: `file:///home/x/a.xq`, or on Windows
/// `file:///D:/x/a.xq` (a backslash is not allowed in a URI).
#[must_use]
pub fn file_uri(path: &Path) -> String {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

/// The path a `file:` URI made by [`file_uri`] names, percent-decoded:
/// `file:///D:/x` is the Windows path `D:/x`, `file:///x` the path `/x`.
pub fn uri_path(uri: &str) -> Option<String> {
    let path = percent_decode(uri.strip_prefix("file://")?)?;
    // `/D:/x` is the Windows path `D:/x`.
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        return Some(path[1..].to_owned());
    }
    Some(path)
}

/// The `file:` URIs of the files of the folder collection `folder`
/// (decision `folder-collections`), for a tool that reads the files under
/// `root` itself; the server asks its sandbox for each folder instead. A
/// folder outside `root` is no collection.
///
/// # Errors
/// `FODC0002` for a folder that cannot be listed or is outside `root`.
pub fn folder_files(
    folder: &urdr_xq_exec::FolderCollection,
    root: &Path,
) -> Result<Vec<String>, DynamicError> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    folder.uris(&mut |path| {
        let unreadable = |why: &dyn std::fmt::Display| {
            error(
                "FODC0002",
                format!("cannot read the folder '{}': {why}", path.display()),
            )
        };
        let dir = path.canonicalize().map_err(|e| unreadable(&e))?;
        if !dir.starts_with(&root) {
            return Err(unreadable(&"it is outside the files this run reads"));
        }
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&dir).map_err(|e| unreadable(&e))? {
            let entry = entry.map_err(|e| unreadable(&e))?;
            let link = entry.file_type().map_err(|e| unreadable(&e))?.is_symlink();
            // A link that leads nowhere is not listed.
            let Ok(metadata) = std::fs::metadata(entry.path()) else {
                continue;
            };
            entries.push(urdr_xq_exec::FileEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                folder: metadata.is_dir(),
                file: metadata.is_file(),
                link,
                size: metadata.len(),
                modified: None,
            });
        }
        Ok(entries)
    })
}

impl Available {
    /// The files of the folder of the suite that the collection URI `uri`
    /// names; `None` if `uri` is not a `file:` URI.
    fn folder(&self, uri: Option<&str>) -> Result<Option<Vec<String>>, DynamicError> {
        let Some(folder) = uri.and_then(urdr_xq_exec::FolderCollection::parse) else {
            return Ok(None);
        };
        folder_files(&folder?, &self.root).map(Some)
    }

    /// The suite file a `file:` URI names, if it is inside the suite.
    pub(crate) fn suite_file(&self, uri: &str) -> Option<PathBuf> {
        let path = uri_path(uri)?;
        let path = Path::new(&path).canonicalize().ok()?;
        let root = self.root.canonicalize().ok()?;
        path.starts_with(&root).then_some(path)
    }
}

/// Reads the external DTD subsets and external entities of suite
/// documents, for XSLT runs, which offer the `dtd` feature: a system
/// identifier is resolved against the base URI of the entity that names
/// it and must be a file inside the suite.
impl urdr_xml_parse::EntityResolver for Available {
    fn resolve(
        &self,
        _public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn std::io::Read>, String)> {
        let missing = || {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("'{system_id}' is not a file of the test suite"),
            )
        };
        let uri = if urdr_xml_parse::uri::has_scheme(system_id) {
            system_id.to_owned()
        } else {
            base.and_then(|b| urdr_xml_parse::uri::resolve_reference(system_id, b))
                .ok_or_else(missing)?
        };
        let file = self.suite_file(&uri).ok_or_else(missing)?;
        Ok((Box::new(std::fs::File::open(file)?), uri))
    }
}

pub(super) fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// For XSLT: what a test can read, for the code of a used package whose
/// `xsl:strip-space` and `xsl:preserve-space` are not the top-level
/// package's.
#[derive(Debug)]
pub struct WithRules(pub Arc<Available>);

impl urdr_xslt::PackageDocuments for WithRules {
    /// The suite's files, each read again with `rules` when `fn:doc`
    /// names it or when it is a document of one of the environment's
    /// collections. A collection member that is not a whole document
    /// of the suite stays as the test read it.
    fn with_rules(&self, rules: &Arc<urdr_xslt::SpaceRules>) -> Arc<dyn AvailableDocuments> {
        let a = &self.0;
        let mut own = Available {
            root: a.root.clone(),
            resources: a.resources.clone(),
            space: Some(Arc::clone(rules)),
            files: a.files.clone(),
            invalid: a.invalid.clone(),
            ..Available::default()
        };
        // Read before `own` has collections: `doc` gives a collection's
        // document for its URI, which would be the one read with the
        // top-level package's rules.
        let again = |i: &SentItem| match i {
            SentItem::Node(n) if n.to_local().kind() == urdr_xdm::NodeKind::Document => n
                .tree()
                .document_uri(n.key())
                .and_then(|uri| own.doc(&uri).ok())
                .map_or_else(|| i.clone(), |d| SentItem::Node(d.to_sent())),
            other => other.clone(),
        };
        let collections = a
            .collections
            .iter()
            .map(|(uri, items)| (uri.clone(), items.iter().map(again).collect()))
            .collect();
        own.collections = collections;
        Arc::new(own)
    }
}

impl AvailableDocuments for Available {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        if let Some(d) = self.documents.get(uri) {
            return Ok(d.to_local());
        }
        if let Some(why) = self.invalid.get(uri) {
            return Err(error("XTTE1510", format!("'{uri}' is not valid: {why}")));
        }
        // A document of a collection is the one `fn:doc` gives for its
        // document URI, so `doc(document-uri($d)) is $d` holds.
        let in_collection = self.collections.values().flatten().find_map(|i| match i {
            SentItem::Node(n) if n.tree().document_uri(n.key()).is_some_and(|d| &*d == uri) => {
                Some(n.to_local())
            }
            _ => None,
        });
        if let Some(d) = in_collection {
            return Ok(d);
        }
        let not_found = || error("FODC0002", format!("there is no document '{uri}'"));
        let file = self
            .files
            .get(uri)
            .cloned()
            .or_else(|| self.suite_file(uri))
            .ok_or_else(not_found)?;
        let mut parsed = self
            .parsed
            .lock()
            .map_err(|_| error("FODC0002", "the document cache is poisoned".into()))?;
        if let Some(t) = parsed.get(&file) {
            return Ok(t.root_handle());
        }
        let bytes = std::fs::read(&file).map_err(|_| not_found())?;
        let options = ParseOptions {
            base_uri: Some(uri),
            // Documents that declare XML 1.1 are read as 1.1.
            xml11: true,
            // XSLT runs read external DTDs and entities.
            resolver: self
                .space
                .is_some()
                .then_some(self as &dyn urdr_xml_parse::EntityResolver),
            ..ParseOptions::default()
        };
        // Without the resolver when the DTD is not in the suite.
        let tree = match &self.space {
            Some(space) => urdr_xslt::parse_source(&bytes, options, space).or_else(|_| {
                urdr_xslt::parse_source(
                    &bytes,
                    ParseOptions {
                        resolver: None,
                        ..options
                    },
                    space,
                )
            }),
            None => parse_tree(&bytes, options),
        }
        .map_err(|e| error("FODC0002", format!("cannot parse '{uri}': {e}")))?;
        parsed.insert(file, Arc::clone(&tree));
        Ok(tree.root_handle())
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok(self
            .collection_items(uri)?
            .into_iter()
            .filter_map(|i| match i {
                Item::Node(n) => Some(n),
                _ => None,
            })
            .collect())
    }

    fn collection_items(&self, uri: Option<&str>) -> Result<Vec<Item>, DynamicError> {
        if let Some(items) = self.collections.get(&uri.map(str::to_owned)) {
            return Ok(items.iter().map(SentItem::to_local).collect());
        }
        // A folder of the suite is the collection of the XML documents in
        // it, in name order (feature `directory-as-collection-uri`), or
        // of the files its `select` names, as in the server (decision
        // `folder-collections`).
        if let Some(files) = self.folder(uri)? {
            return files.iter().map(|f| self.doc(f).map(Item::Node)).collect();
        }
        None.ok_or_else(|| {
            error(
                "FODC0002",
                match uri {
                    Some(u) => format!("there is no collection '{u}'"),
                    None => "there is no default collection".into(),
                },
            )
        })
    }

    fn uri_collection(&self, uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        // The files of a folder are listed, not read.
        if !self.collections.contains_key(&uri.map(str::to_owned))
            && let Some(files) = self.folder(uri)?
        {
            return Ok(files);
        }
        // Documents of a collection are only reachable as nodes here.
        let nodes = self.collection(uri)?;
        Ok(nodes
            .iter()
            .filter_map(|n| n.tree().document_uri(n.key()))
            .map(|u| u.to_string())
            .collect())
    }

    fn resource_bytes(&self, uri: &str) -> Result<Vec<u8>, DynamicError> {
        let file = match self.resources.get(uri) {
            Some(r) => r.file.clone(),
            None => self
                .suite_file(uri)
                .ok_or_else(|| error("FOUT1170", format!("there is no resource '{uri}'")))?,
        };
        std::fs::read(&file).map_err(|e| error("FOUT1170", format!("cannot read '{uri}': {e}")))
    }

    fn unparsed_text(&self, uri: &str, encoding: Option<&str>) -> Result<String, DynamicError> {
        // An encoding the reader does not know is an error even when the
        // resource declares its own.
        if let Some(e) = encoding
            && decode(b"", Some(e)).is_none()
        {
            return Err(error(
                "FOUT1190",
                format!("the encoding '{e}' is not supported"),
            ));
        }
        let (file, declared) = match self.resources.get(uri) {
            Some(r) => (r.file.clone(), r.encoding.as_deref()),
            None => (
                self.suite_file(uri)
                    .ok_or_else(|| error("FOUT1170", format!("there is no resource '{uri}'")))?,
                None,
            ),
        };
        let bytes = std::fs::read(&file)
            .map_err(|e| error("FOUT1170", format!("cannot read '{uri}': {e}")))?;
        // As the engine reads files: with no encoding named, an XML
        // declaration at the start of the resource names it.
        let sniffed = urdr_xml_parse::declared_encoding(&bytes)
            .filter(|label| !label.to_ascii_lowercase().starts_with("utf-16"));
        decode(&bytes, declared.or(encoding).or(sniffed.as_deref()))
            .ok_or_else(|| error("FOUT1190", format!("cannot decode '{uri}'")))
    }
}

/// Reads an expected-result file of a catalog: in `encoding` when the
/// assertion names one, else in the encoding its XML declaration names,
/// else in UTF-8.
pub(crate) fn read_expected(
    file: &std::path::Path,
    encoding: Option<&str>,
) -> Result<String, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let sniffed = urdr_xml_parse::declared_encoding(&bytes);
    match encoding.or(sniffed.as_deref()) {
        // UTF-8 as it is, with a byte order mark the test may ask for.
        None => String::from_utf8(bytes).ok(),
        named => decode(&bytes, named),
    }
    .ok_or_else(|| format!("cannot decode {}", file.display()))
}

/// Decodes a text resource: a byte order mark wins, then `encoding`, then
/// UTF-8.
fn decode(bytes: &[u8], encoding: Option<&str>) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8(rest.to_vec()).ok();
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return utf16(rest, false);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return utf16(rest, true);
    }
    match encoding.map(|e| e.trim().to_ascii_lowercase()).as_deref() {
        None | Some("utf-8" | "utf8") => String::from_utf8(bytes.to_vec()).ok(),
        Some("utf-16" | "utf-16be") => utf16(bytes, true),
        Some("utf-16le") => utf16(bytes, false),
        Some("iso-8859-1" | "latin1" | "latin-1") => {
            Some(bytes.iter().map(|&b| char::from(b)).collect())
        }
        Some("us-ascii" | "ascii") => bytes
            .is_ascii()
            .then(|| bytes.iter().map(|&b| char::from(b)).collect()),
        Some(_) => None,
    }
}

fn utf16(bytes: &[u8], big_endian: bool) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units = pairs.iter().map(|&c| {
        if big_endian {
            u16::from_be_bytes(c)
        } else {
            u16::from_le_bytes(c)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn decoding() {
        assert_eq!(decode(b"\xEF\xBB\xBFa", None).unwrap(), "a");
        assert_eq!(decode(b"\xFF\xFEa\0", None).unwrap(), "a");
        assert_eq!(decode(b"\0a", Some("UTF-16")).unwrap(), "a");
        assert_eq!(decode(b"\xE9", Some("iso-8859-1")).unwrap(), "é");
        assert!(decode(b"\xE9", None).is_none());
        assert!(decode(b"a", Some("klingon")).is_none());
    }

    #[test]
    fn files_outside_the_suite_are_not_read() {
        let a = Available {
            root: std::env::temp_dir().join("urdr-no-such-suite"),
            ..Available::default()
        };
        assert!(a.unparsed_text("file:///etc/hostname", None).is_err());
        assert!(a.doc("file:///etc/hostname").is_err());
    }

    #[test]
    fn a_package_reads_documents_and_collections_with_its_own_rules() {
        use urdr_xslt::PackageDocuments;
        // A suite file with whitespace between its elements, read with
        // rules that strip nothing, as a document and in a collection.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/engine");
        let uri = file_uri(&root.join("engine.xml"));
        let mut top = Available {
            root,
            space: Some(Arc::default()),
            ..Available::default()
        };
        let spaces = |d: &NodeHandle| {
            let element = d
                .children()
                .find(|c| c.kind() == urdr_xdm::NodeKind::Element);
            element.map_or(0, |e| {
                e.children()
                    .filter(|c| c.kind() == urdr_xdm::NodeKind::Text)
                    .filter(|c| c.string_value().trim().is_empty())
                    .count()
            })
        };
        let member = top.doc(&uri).unwrap();
        assert!(spaces(&member) > 0);
        top.collections
            .insert(None, vec![SentItem::Node(member.to_sent())]);
        // A used package that strips everything.
        let stylesheet = urdr_xslt::read_stylesheet(
            br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                  <xsl:strip-space elements="*"/></xsl:stylesheet>"#,
            "file:///s.xsl",
            &urdr_xslt::CompileOptions::default(),
        )
        .unwrap();
        let rules = Arc::new(urdr_xslt::SpaceRules::of(&stylesheet));
        let package = WithRules(Arc::new(top)).with_rules(&rules);
        let read = package.doc(&uri).unwrap();
        assert_eq!(spaces(&read), 0);
        let collected = package.collection(None).unwrap();
        assert_eq!(collected.len(), 1);
        assert_eq!(spaces(&collected[0]), 0);
        // One URI, one node, in the collection and through `fn:doc`.
        assert!(collected[0].tree().tree_id() == read.tree().tree_id());
        assert!(collected[0].tree().tree_id() != member.tree().tree_id());
    }

    #[test]
    fn an_invalid_source_fails_when_it_is_read() {
        let a = Available {
            invalid: HashMap::from([("file:///s/bad.xml".to_owned(), "cvc-elt.1".to_owned())]),
            ..Available::default()
        };
        let e = a.doc("file:///s/bad.xml").unwrap_err();
        assert_eq!(e.code, "XTTE1510");
        assert!(e.message.contains("cvc-elt.1"), "{}", e.message);
    }
}
