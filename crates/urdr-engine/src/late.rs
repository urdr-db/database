//! Stored documents a query or stylesheet names with an address it
//! computes, read when it first asks for them (decision `late-reads`).
//!
//! Everything a query names with a literal or an external variable is
//! still read before it runs ([`crate::available`]). A call of `fn:doc`
//! or `fn:doc-available` whose address is computed, such as the
//! `document('../i18n.xml', document(''))` of the TEI stylesheets or an
//! address built from a parameter, is read when the evaluator first asks
//! for it, with the permissions of the user running it, and counted
//! against the query's memory limit. The evaluator then waits for
//! storage for that one read.
//!
//! The read uses the same snapshot as the documents read before the run,
//! so the query sees each database as of one moment: when its plan has
//! such a call, each database's snapshot is pinned on the database's
//! thread ([`Pins`]) until the query ends. A database the query did not
//! read before it ran is pinned at its first late read. In an open
//! transaction, the transaction's own snapshot is used, which sees its
//! changes.
//!
//! Each document is read once per query: the same URI gives the same
//! document node.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use urdr_catalog::DocumentKind;
use urdr_nodestore::StoredDocument;
use urdr_xdm::{NodeHandle, TreeSource};
use urdr_xq_exec::{DynamicError, Interrupt, Reservation};
use urdr_xq_plan::Span;

use crate::error::{EngineError, ErrorCode};
use crate::resources::{Resources, catalog_error, split_document};
use crate::txns::Scope;

/// A pin left this long without a read is dropped, in case the query
/// holding it went away without releasing it. A later read of that query
/// then takes, and pins, a newer snapshot.
const PIN_IDLE: Duration = Duration::from_secs(600);

/// The snapshots pinned on a database thread for queries that may read
/// documents late.
#[derive(Default)]
pub(crate) struct Pins {
    pins: RefCell<HashMap<u64, (urdr_txn::Snapshot, Instant)>>,
    next: Cell<u64>,
}

impl Pins {
    /// Whether no snapshot is pinned.
    pub(crate) fn is_empty(&self) -> bool {
        self.pins.borrow().is_empty()
    }

    /// Pins `snapshot` and gives its number.
    pub(crate) fn open(&self, snapshot: urdr_txn::Snapshot) -> u64 {
        let now = Instant::now();
        let mut pins = self.pins.borrow_mut();
        pins.retain(|_, (_, used)| now.duration_since(*used) < PIN_IDLE);
        let id = self.next.get() + 1;
        self.next.set(id);
        pins.insert(id, (snapshot, now));
        id
    }

    /// The pinned snapshot `id`, if it is still pinned.
    fn get(&self, id: u64) -> Option<urdr_txn::Snapshot> {
        let mut pins = self.pins.borrow_mut();
        let (snapshot, used) = pins.get_mut(&id)?;
        *used = Instant::now();
        Some(snapshot.clone())
    }

    fn close(&self, id: u64) {
        self.pins.borrow_mut().remove(&id);
    }
}

/// What reading a document late gave, and the memory it holds.
type Read = (
    Result<urdr_xdm::SentNode, DynamicError>,
    Option<Reservation>,
);

/// The documents one query reads late, and the snapshots it pinned.
pub(crate) struct LateReads {
    resources: Arc<Resources>,
    user: String,
    /// The open transaction the query runs in: its database and ID.
    txn: Option<(String, u64)>,
    /// The pinned snapshot of each database, by name.
    pins: Mutex<HashMap<String, u64>>,
    /// The query's interrupt, which the documents are counted against.
    interrupt: OnceLock<Interrupt>,
    /// The documents read, by database and path.
    docs: Mutex<HashMap<(String, String), Read>>,
}

impl std::fmt::Debug for LateReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LateReads")
            .field("user", &self.user)
            .field("txn", &self.txn)
            .finish_non_exhaustive()
    }
}

impl LateReads {
    pub(crate) fn new(resources: &Arc<Resources>, user: &str, txn: Option<(&str, u64)>) -> Self {
        Self {
            resources: Arc::clone(resources),
            user: user.to_owned(),
            txn: txn.map(|(d, id)| (d.to_owned(), id)),
            pins: Mutex::default(),
            interrupt: OnceLock::new(),
            docs: Mutex::default(),
        }
    }

    /// Takes over the pinned snapshot `pin` of database `db`, read before
    /// the query ran: late reads there use it, and it is released when
    /// the query ends.
    pub(crate) fn adopt(&self, db: &str, pin: u64) {
        let old = self
            .pins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(db.to_owned(), pin);
        if let Some(old) = old {
            self.release(db, old);
        }
    }

    /// Counts the documents read late against `interrupt`'s memory limit,
    /// with all the query holds. The first call wins.
    pub(crate) fn count_memory_in(&self, interrupt: &Interrupt) {
        let _ = self.interrupt.set(interrupt.clone());
    }

    /// The document node of `path` in database `db`, read now if it was
    /// not read before; `uri` names it in messages.
    pub(crate) fn doc(&self, db: &str, path: &str, uri: &str) -> Result<NodeHandle, DynamicError> {
        let key = (db.to_owned(), path.to_owned());
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((got, _)) = docs.get(&key) {
            return got
                .as_ref()
                .map(urdr_xdm::SentNode::to_local)
                .map_err(Clone::clone);
        }
        let (got, held) = match self.read(db, path) {
            Ok((doc, size)) => {
                // Over the memory limit, the query fails, and the document
                // is not kept.
                let held = match self.interrupt.get() {
                    Some(i) => Some(i.reserve(size, Span::default())?),
                    None => None,
                };
                let root = doc.root();
                let tree: Arc<dyn TreeSource> = doc as Arc<dyn TreeSource>;
                (Ok(urdr_xdm::SentNode::new(tree, root)), held)
            }
            Err(e) => (Err(late_error(db, path, uri, &e)), None),
        };
        // Kept in the form that crosses threads: the threads of a query
        // read the same table.
        let node = got
            .as_ref()
            .map(urdr_xdm::SentNode::to_local)
            .map_err(Clone::clone);
        docs.insert(key, (got, held));
        node
    }

    /// The document [`Self::doc`] gave for `path` of database `db`, if it
    /// has read it: nothing is read and nothing is checked again, as the
    /// user's permission was when it was read.
    pub(crate) fn at_hand(&self, db: &str, path: &str) -> Option<NodeHandle> {
        let docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        let (got, _) = docs.get(&(db.to_owned(), path.to_owned()))?;
        got.as_ref().ok().map(urdr_xdm::SentNode::to_local)
    }

    /// Reads document `path` of database `db` as the user may, in the
    /// query's snapshot of it, and gives its stored size.
    fn read(&self, db: &str, path: &str) -> Result<(Arc<StoredDocument>, usize), EngineError> {
        let (collection, name) = split_document(path)?;
        crate::names::database(db)?;
        self.resources.check(
            &self.user,
            &urdr_security::access::Action::Read {
                database: db,
                collection: &collection,
            },
        )?;
        let worker = self.resources.worker(db)?;
        let scope = match &self.txn {
            Some((d, id)) if d == db => Scope::Open(*id),
            _ => Scope::Auto,
        };
        let pin = self
            .pins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(db)
            .copied();
        let user = self.user.clone();
        let uri = crate::available::join(db, path);
        let path = path.to_owned();
        let (first, size, pinned) = worker.call(move |ctx| {
            Box::pin(async move {
                let (snapshot, pinned) = match (scope, pin.and_then(|id| ctx.pins.get(id))) {
                    (Scope::Open(_), _) => (crate::txns::snapshot(ctx, scope, &user)?, None),
                    (Scope::Auto, Some(s)) => (s, None),
                    // The first read of this database, or the pin was
                    // dropped: this snapshot is the query's from now on.
                    (Scope::Auto, None) => {
                        let s = ctx.db.snapshot();
                        let id = ctx.pins.open(s.clone());
                        (s, Some(id))
                    }
                };
                let info = ctx
                    .catalog
                    .document(&snapshot, &collection, &name)
                    .await
                    .map_err(catalog_error)?;
                match info {
                    Some(d) if d.kind == DocumentKind::Xml => {
                        let size = usize::try_from(d.size).unwrap_or(usize::MAX);
                        let first =
                            crate::resources::fetch_xml(ctx, snapshot, scope, d.id, path).await?;
                        Ok((first, size, pinned))
                    }
                    _ => {
                        if let Some(id) = pinned {
                            ctx.pins.close(id);
                        }
                        Err(crate::resources::not_found("document", &path))
                    }
                }
            })
        })?;
        if let Some(id) = pinned {
            self.adopt(db, id);
        }
        let doc = crate::resources::decoded_xml(&worker, first, uri)?;
        Ok((doc, size))
    }

    fn release(&self, db: &str, pin: u64) {
        let _ = self.resources.call(db, move |ctx| {
            Box::pin(async move {
                ctx.pins.close(pin);
                Ok(())
            })
        });
    }
}

impl Drop for LateReads {
    fn drop(&mut self) {
        let pins = std::mem::take(self.pins.get_mut().unwrap_or_else(|e| e.into_inner()));
        for (db, pin) in pins {
            self.release(&db, pin);
        }
    }
}

/// Why a document could not be read late, as `fn:doc` reports it.
fn late_error(db: &str, path: &str, uri: &str, e: &EngineError) -> DynamicError {
    match e.code {
        // As for a document named before the query ran: it is missing,
        // not XML, or the user may not read it.
        c if c == ErrorCode::RES0001 || c == ErrorCode::PERM0001 => {
            crate::available::unavailable(format!(
                "document {:?} does not exist, is not XML, or you may not read it",
                crate::available::join(db, path)
            ))
        }
        _ => {
            let mut d = DynamicError::w3c(
                e.code.local_name,
                format!("cannot read {uri:?}: {}", e.message),
                Span::default(),
            );
            d.namespace = e.code.namespace_uri;
            d
        }
    }
}
