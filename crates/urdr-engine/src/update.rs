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
use urdr_xdm::{TreeId, TreeSource};
use urdr_xml_parse::Event;
use urdr_xq_update::{PendingUpdates, UpdateError, document_version, rebuild};

use crate::W3C_ERRORS;
use crate::available::Available;
use crate::error::{EngineError, ErrorCode};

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

/// The changes of one updating query: the database they are in, and
/// the new versions.
pub(crate) struct Changes {
    pub(crate) database: String,
    pub(crate) documents: Vec<Change>,
}

fn update_error(e: UpdateError) -> EngineError {
    EngineError::query(W3C_ERRORS, e.code, e.message, (0, 0))
}

/// Checks `pul` and works out the new version of every stored document
/// it changes; `None` when it changes none. Updates of trees the query
/// made itself are checked and then dropped, as they change nothing that
/// lasts.
///
/// # Errors
/// The list's own errors (`XUDY0015`, `XUDY0021`...), `urdr:NIMP0001` for
/// `fn:put` (not yet), and `urdr:TXN0002` for changes in more than one
/// database (decision U-D3).
pub(crate) fn changes(
    pul: &PendingUpdates,
    available: Option<&Available>,
) -> Result<Option<Changes>, EngineError> {
    if pul.is_empty() {
        return Ok(None);
    }
    pul.check().map_err(update_error)?;
    if pul.puts().next().is_some() {
        return Err(EngineError::new(
            ErrorCode::NIMP0001,
            "fn:put into a database is not supported yet",
        ));
    }
    let mut stored: HashMap<TreeId, (&str, &str, &Arc<StoredDocument>)> = HashMap::new();
    if let Some(a) = available {
        for (db, got) in &a.databases {
            for (path, doc) in &got.docs {
                stored.insert(doc.tree_id(), (db.as_str(), path.as_str(), doc));
            }
        }
    }
    let mut database: Option<&str> = None;
    let mut documents = Vec::new();
    for edits in pul.edits() {
        let Some(&(db, path, doc)) = stored.get(&edits.root.tree().tree_id()) else {
            rebuild(&edits).map_err(update_error)?;
            continue;
        };
        if database.is_some_and(|d| d != db) {
            return Err(EngineError::new(
                ErrorCode::TXN0002,
                "an update query can change documents of one database only",
            ));
        }
        database = Some(db);
        let version = document_version(&edits).map_err(update_error)?;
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
    Ok(database.map(|d| Changes {
        database: d.to_owned(),
        documents,
    }))
}
