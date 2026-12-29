//! Update queries on stored documents (U-04, `docs/work-packages/update.md`).
//!
//! An updating query reads one snapshot and builds its pending update
//! list like any query. The list is checked, and each stored document it
//! changes becomes a new version: its events, with the label each node
//! keeps from the version the query read. All of them are then written
//! in one transaction on the database's thread, which refuses with
//! `urdr:TXN0001` if any of them changed since the query read it (Martin's
//! choice: the query runs beside other work and is checked when it saves).

use std::collections::HashMap;
use std::sync::Arc;

use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_xdm::{Item, NodeHandle, Sequence, TreeId, TreeSource};
use urdr_xml_parse::{Event, ParseOptions, parse_to_events};
use urdr_xml_serialize::Params;
use urdr_xq_update::{PendingUpdates, Primitive, UpdateError, apply, document_version, rebuild};

use crate::W3C_ERRORS;
use crate::available::{Available, parse_uri};
use crate::error::{EngineError, ErrorCode};
use crate::resources::{split_document, xml_error};

/// The next version of one stored document.
pub(crate) struct Change {
    /// The document's path in its database, `collection/name`.
    pub(crate) path: String,
    /// The version the query read.
    pub(crate) old: Arc<StoredDocument>,
    /// The new version's events.
    pub(crate) events: Vec<Event>,
    /// For each node of the new version, the label it keeps.
    pub(crate) kept: Vec<Option<OrdPath>>,
}

/// The changes of one updating query, all in one database.
pub(crate) struct Changes {
    pub(crate) database: String,
    /// Documents the query read that `fn:put` or the document functions
    /// replace, delete or move: the save must find them at the version
    /// the query read, as it must the documents in `documents`.
    pub(crate) unchanged: Vec<(String, Arc<StoredDocument>)>,
    /// New versions of documents, saved first.
    pub(crate) documents: Vec<Change>,
    /// `urdr:rename-document`: `(path, new path)`, applied next.
    pub(crate) renames: Vec<(String, String)>,
    /// `urdr:delete-document`: paths, applied next.
    pub(crate) deletes: Vec<String>,
    /// `fn:put`: paths and the events of the documents to store there,
    /// applied last.
    pub(crate) puts: Vec<(String, Vec<Event>)>,
    /// How many documents the changes create, change, move or delete.
    pub(crate) count: u64,
}

fn update_error(e: UpdateError) -> EngineError {
    EngineError::query(W3C_ERRORS, e.code, e.message, (0, 0))
}

/// What a document operation does with its document.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Put,
    Delete,
    RenameFrom,
    RenameTo,
}

impl Operation {
    fn describe(self) -> &'static str {
        match self {
            Self::Put => "stores (fn:put)",
            Self::Delete => "deletes (urdr:delete-document)",
            Self::RenameFrom => "renames (urdr:rename-document)",
            Self::RenameTo => "renames a document to (urdr:rename-document)",
        }
    }
}

/// Collects the database and the documents the query's changes touch.
struct Touched<'a> {
    database: Option<String>,
    /// The documents the document operations name, in order, with what
    /// they do with them.
    named: Vec<(String, Operation)>,
    stored: &'a HashMap<TreeId, (&'a str, &'a str, &'a Arc<StoredDocument>)>,
}

impl Touched<'_> {
    fn database(&mut self, db: &str) -> Result<(), EngineError> {
        match &self.database {
            Some(d) if d != db => Err(EngineError::new(
                ErrorCode::TXN0002,
                "an update query can change documents of one database only",
            )),
            Some(_) => Ok(()),
            None => {
                self.database = Some(db.to_owned());
                Ok(())
            }
        }
    }

    /// The path of the document `uri` names, after checking that no
    /// other document operation names it (decision U-D6).
    fn name(&mut self, uri: &str, op: Operation) -> Result<String, EngineError> {
        let bad = || {
            if op == Operation::Put {
                EngineError::query(
                    W3C_ERRORS,
                    "FOUP0002",
                    format!("fn:put cannot store at {uri:?}: name a document as database/path"),
                    (0, 0),
                )
            } else {
                EngineError::new(
                    ErrorCode::RES0003,
                    format!("{uri:?} does not name a document as database/path"),
                )
            }
        };
        let (db, path) = parse_uri(uri).ok_or_else(bad)?;
        split_document(&path).map_err(|_| bad())?;
        self.database(&db)?;
        if let Some((_, other)) = self.named.iter().find(|(p, _)| *p == path) {
            if op == Operation::Put && *other == Operation::Put {
                return Err(EngineError::query(
                    W3C_ERRORS,
                    "XUDY0031",
                    format!("two fn:put calls store at /{db}/{path}"),
                    (0, 0),
                ));
            }
            return Err(EngineError::new(
                ErrorCode::UPD0001,
                format!(
                    "the query both {} and {} /{db}/{path}; nothing was changed",
                    other.describe(),
                    op.describe()
                ),
            ));
        }
        self.named.push((path.clone(), op));
        Ok(path)
    }
}

/// Checks `pul` and works out what it changes in stored data: the new
/// version of every stored document it changes, and the documents
/// `fn:put` stores and the document functions delete and rename (decision
/// U-D4); `None` when it changes nothing stored. Updates of trees the
/// query made itself are checked and then dropped, as they change nothing
/// that lasts, unless `fn:put` stores them.
///
/// # Errors
/// The list's own errors (`XUDY0015`, `XUDY0021`...); `FOUP0002` or
/// `urdr:RES0003` for a URI that names no document; `urdr:UPD0001` when
/// two document operations name one document (`XUDY0031` for two
/// `fn:put`); `urdr:TXN0002` for changes in more than one database
/// (decision U-D3); `urdr:DOC0001` if a stored node breaks a parser
/// limit, or a stored document would not have exactly one root element
/// (decision `one-root`); `urdr:NIMP0001` for a change to a document the query read only
/// in part, which the engine does not do.
pub(crate) fn changes(
    pul: &PendingUpdates,
    available: Option<&Available>,
) -> Result<Option<Changes>, EngineError> {
    if pul.is_empty() {
        return Ok(None);
    }
    pul.check().map_err(update_error)?;
    let mut stored: HashMap<TreeId, (&str, &str, &Arc<StoredDocument>)> = HashMap::new();
    let mut read: HashMap<(&str, &str), &Arc<StoredDocument>> = HashMap::new();
    if let Some(a) = available {
        for (db, got) in &a.databases {
            for (path, doc) in &got.docs {
                stored.insert(doc.tree_id(), (db.as_str(), path.as_str(), doc));
                read.insert((db.as_str(), path.as_str()), doc);
            }
        }
    }
    let mut touched = Touched {
        database: None,
        named: Vec::new(),
        stored: &stored,
    };
    let mut renames = Vec::new();
    let mut deletes = Vec::new();
    let mut put_nodes = Vec::new();
    for p in pul.primitives() {
        match p {
            Primitive::Put { node, uri } => {
                put_nodes.push((touched.name(uri, Operation::Put)?, node));
            }
            Primitive::DeleteDocument { uri } => {
                deletes.push(touched.name(uri, Operation::Delete)?);
            }
            Primitive::RenameDocument { uri, to } => {
                let from = touched.name(uri, Operation::RenameFrom)?;
                renames.push((from, touched.name(to, Operation::RenameTo)?));
            }
            _ => {}
        }
    }
    let mut documents = Vec::new();
    for edits in pul.edits() {
        let Some(&(db, path, doc)) = touched.stored.get(&edits.root.tree().tree_id()) else {
            rebuild(&edits).map_err(update_error)?;
            continue;
        };
        touched.database(db)?;
        // The new version is built from the tree the query read. One read
        // in part for looking only (decision `partial-reads`) lacks what
        // is next to the nodes it was read for. The engine reads what a
        // query changes whole, or around those nodes (decision
        // `edit-reads`); this refuses the save, and changes nothing,
        // should one ever slip through.
        if doc.is_partial() && doc.whole_parts().is_empty() {
            return Err(EngineError::new(
                ErrorCode::NIMP0001,
                format!(
                    "document {path:?} was read only in part, so this update cannot \
                     change it; nothing was changed"
                ),
            ));
        }
        let version = document_version(&edits).map_err(update_error)?;
        // Under `declare revalidation strict` or `lax` the new version
        // must be valid. Stored documents keep no types (SA-D2), so it is
        // checked and then stored as it is.
        if let Some(r) = pul.revalidation() {
            let tree = rebuild(&edits).map_err(update_error)?;
            (r.validate)(&tree.root_handle()).map_err(update_error)?;
        }
        // A document the query replaces or deletes gets no new version
        // first; one it renames does, before it moves.
        let replaced = touched
            .named
            .iter()
            .any(|(p, op)| p == path && matches!(op, Operation::Put | Operation::Delete));
        if replaced {
            continue;
        }
        one_root(&version.events, &format!("/{db}/{path}"))?;
        let kept = version
            .origins
            .iter()
            .map(|o| o.and_then(|k| doc.label(k).cloned()))
            .collect();
        documents.push(Change {
            path: path.to_owned(),
            old: Arc::clone(doc),
            events: version.events,
            kept,
        });
    }
    let Some(database) = touched.database else {
        return Ok(None);
    };
    let puts = put_documents(pul, put_nodes)?;
    let unchanged = touched
        .named
        .iter()
        .filter(|(_, op)| *op != Operation::RenameTo)
        .filter(|(path, _)| !documents.iter().any(|c| c.path == *path))
        .filter_map(|(path, _)| {
            read.get(&(database.as_str(), path.as_str()))
                .map(|doc| (path.clone(), Arc::clone(doc)))
        })
        .collect();
    let mut paths: Vec<&str> = documents.iter().map(|c| c.path.as_str()).collect();
    paths.extend(
        touched
            .named
            .iter()
            .filter(|(_, op)| *op != Operation::RenameTo)
            .map(|(p, _)| p.as_str()),
    );
    paths.sort_unstable();
    paths.dedup();
    let count = paths.len() as u64;
    Ok(Some(Changes {
        database,
        unchanged,
        documents,
        renames,
        deletes,
        puts,
        count,
    }))
}

/// Refuses a new version of the stored document at `path` that is no XML
/// document (decision `one-root`): one without exactly one root element,
/// or with text beside it. XQuery Update allows it, but nobody could
/// store that text again.
///
/// # Errors
/// `urdr:DOC0001`.
fn one_root(events: &[Event], path: &str) -> Result<(), EngineError> {
    let mut depth = 0usize;
    let mut roots = 0usize;
    let mut text = false;
    for e in events {
        match e {
            Event::StartElement(_) => {
                roots += usize::from(depth == 0);
                depth += 1;
            }
            Event::EndElement(_) => depth = depth.saturating_sub(1),
            Event::Text(_) | Event::CData(_) => text |= depth == 0,
            _ => {}
        }
    }
    let left = match (roots, text) {
        (1, false) => return Ok(()),
        (1, true) => "with text outside its root element".to_owned(),
        (0, _) => "without a root element".to_owned(),
        (n, _) => format!("with {n} root elements"),
    };
    Err(EngineError::new(
        ErrorCode::DOC0001,
        format!(
            "the update would leave {path} {left}; a stored document has exactly one, \
             and nothing but comments and processing instructions beside it. Nothing \
             was changed"
        ),
    ))
}

/// The documents `fn:put` stores, as parser events: each node as the
/// updates left it, written out and read back as a file would be, so an
/// element becomes the document element of a new document.
fn put_documents(
    pul: &PendingUpdates,
    nodes: Vec<(String, &NodeHandle)>,
) -> Result<Vec<(String, Vec<Event>)>, EngineError> {
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    let applied = apply(pul).map_err(update_error)?;
    let params = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    nodes
        .into_iter()
        .map(|(path, node)| {
            let node = applied.new_node(node).unwrap_or(node).clone();
            let text = urdr_xml_serialize::serialize(&Sequence::one(Item::Node(node)), &params)
                .map_err(|e| {
                    EngineError::query(W3C_ERRORS, e.code(), e.message().to_owned(), (0, 0))
                })?;
            let events = parse_to_events(text.as_bytes(), ParseOptions::default())
                .map_err(|e| xml_error(&e))?;
            Ok((path, events))
        })
        .collect()
}
