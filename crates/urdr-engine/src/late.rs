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
//!
//! The threads of a query may read different documents at the same time
//! (decision `late-reads`, "Several at once"): a turn of a divided loop
//! does not wait for the turns before it to read one. So nothing here
//! may depend on which thread reads first. Two threads that ask for the
//! same document get one read; the first read of a database, which
//! takes its snapshot, is made by one thread at a time; and a document
//! stands among the trees of the query by its address
//! ([`urdr_xdm::Place::named`]), not by when it was read.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use urdr_catalog::DocumentKind;
use urdr_nodestore::StoredDocument;
use urdr_xdm::{NodeHandle, Place, TreeId, TreeMark, TreeSource};
use urdr_xq_exec::{DynamicError, Interrupt, Reservation};
use urdr_xq_plan::Span;

use crate::error::{EngineError, ErrorCode};
use crate::resources::{Resources, catalog_error, split_document};
use crate::txns::Scope;

/// A pin left this long without a read is dropped, in case the query
/// holding it went away without releasing it. A later read of that query
/// then takes, and pins, a newer snapshot.
const PIN_IDLE: Duration = Duration::from_secs(600);

/// What a pinned snapshot is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinFor {
    /// Documents named by computed addresses. A compaction is refused
    /// while there is such a pin.
    Late,
    /// The documents of collections, read as the query comes to them
    /// ([`crate::pieces`]). A compaction waits for the query to end, as
    /// it does for reads between batches. Never dropped for being idle: a
    /// query may work on what it fetched for as long as it is let run,
    /// and lets go of the pin however it ends ([`LateReads`]).
    Pieces,
    /// The result of a query that has ended, which still reads documents
    /// it put back ([`crate::shelf`]). A compaction waits for it too, but
    /// the pin is dropped when nothing was read for [`RESULT_IDLE`]: a
    /// client that reads its result slowly, or has gone away, must not
    /// hold up a compaction for ever.
    Results,
}

/// How long the result of a query may go without reading a document
/// before its snapshot is let go. A result that is read on after that
/// ends with an error if it needs a document that was put back.
const RESULT_IDLE: Duration = Duration::from_secs(300);

/// A pinned snapshot, and when it was last read.
struct Pin {
    snapshot: urdr_txn::Snapshot,
    used: Instant,
    purpose: PinFor,
}

/// The snapshots pinned on a database thread for queries that may read
/// documents while they run.
#[derive(Default)]
pub(crate) struct Pins {
    pins: RefCell<HashMap<u64, Pin>>,
    next: Cell<u64>,
}

impl Pins {
    /// Whether no snapshot is pinned for `purpose`.
    pub(crate) fn none_for(&self, purpose: PinFor) -> bool {
        self.pins.borrow().values().all(|p| p.purpose != purpose)
    }

    /// Pins `snapshot` and gives its number.
    pub(crate) fn open(&self, snapshot: urdr_txn::Snapshot, purpose: PinFor) -> u64 {
        let now = Instant::now();
        let mut pins = self.pins.borrow_mut();
        pins.retain(|_, p| p.purpose != PinFor::Late || now.duration_since(p.used) < PIN_IDLE);
        let id = self.next.get() + 1;
        self.next.set(id);
        pins.insert(
            id,
            Pin {
                snapshot,
                used: now,
                purpose,
            },
        );
        id
    }

    /// Lets go of the snapshots of results no one reads on.
    pub(crate) fn expire(&self) {
        self.expire_idle(RESULT_IDLE);
    }

    pub(crate) fn expire_idle(&self, idle: Duration) {
        let now = Instant::now();
        self.pins
            .borrow_mut()
            .retain(|_, p| p.purpose != PinFor::Results || now.duration_since(p.used) < idle);
    }

    /// Keeps the pin `id` for the result of its query from now on.
    fn for_results(&self, id: u64) {
        if let Some(pin) = self.pins.borrow_mut().get_mut(&id) {
            pin.purpose = PinFor::Results;
            pin.used = Instant::now();
        }
    }

    /// The pinned snapshot `id`, if it is still pinned.
    pub(crate) fn get(&self, id: u64) -> Option<urdr_txn::Snapshot> {
        let mut pins = self.pins.borrow_mut();
        let pin = pins.get_mut(&id)?;
        pin.used = Instant::now();
        Some(pin.snapshot.clone())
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

/// One document of the table: empty until the first thread that asks for
/// it has read it, which the others that ask meanwhile wait for.
type Slot = Arc<Mutex<Option<Read>>>;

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
    docs: Mutex<HashMap<(String, String), Slot>>,
    /// Held by the thread that makes the first read of a database, which
    /// takes the database's snapshot for the query.
    first: Mutex<()>,
    /// The place the documents stand under, each by its address: taken
    /// when the query begins, so they stand together where the query's
    /// own trees begin.
    under: Place,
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
            first: Mutex::default(),
            under: Place::for_division(),
        }
    }

    /// The place the documents the query reads while it runs stand under,
    /// each by its address.
    pub(crate) fn under(&self) -> &Place {
        &self.under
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
    /// not read before; `uri` names it in messages. Any thread of the
    /// query may call this at any time: a thread that asks for a
    /// document another is reading waits for that read.
    pub(crate) fn doc(&self, db: &str, path: &str, uri: &str) -> Result<NodeHandle, DynamicError> {
        let slot = {
            let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(docs.entry((db.to_owned(), path.to_owned())).or_default())
        };
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((got, _)) = &*slot {
            return got
                .as_ref()
                .map(urdr_xdm::SentNode::to_local)
                .map_err(Clone::clone);
        }
        // The document is the same tree whichever thread reads it, so it
        // is not counted as one this thread made: what a thread does
        // next must not depend on whether it or another read it.
        let made = TreeId::made_here();
        let read = self.read(db, path);
        TreeId::made_here_back(made);
        let (got, held) = match read {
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
            Err(e) => (
                Err(late_error(&crate::available::join(db, path), uri, &e)),
                None,
            ),
        };
        // Kept in the form that crosses threads: the threads of a query
        // read the same table.
        let node = got
            .as_ref()
            .map(urdr_xdm::SentNode::to_local)
            .map_err(Clone::clone);
        *slot = Some((got, held));
        node
    }

    /// The document [`Self::doc`] gave for `path` of database `db`, if it
    /// has read it: nothing is read and nothing is checked again, as the
    /// user's permission was when it was read. A document another thread
    /// is reading now is not at hand yet.
    pub(crate) fn at_hand(&self, db: &str, path: &str) -> Option<NodeHandle> {
        let slot = {
            let docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(docs.get(&(db.to_owned(), path.to_owned()))?)
        };
        let slot = slot.try_lock().ok()?;
        let (got, _) = slot.as_ref()?;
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
        // The first read of a database takes its snapshot for the query.
        // One thread at a time makes it, and the others then find the
        // snapshot it pinned: two threads would take two snapshots, and
        // the query would see the database as of two moments.
        let mut first = None;
        let pin = loop {
            let pin = self
                .pins
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(db)
                .copied();
            if pin.is_some() || matches!(scope, Scope::Open(_)) || first.is_some() {
                break pin;
            }
            first = Some(self.first.lock().unwrap_or_else(|e| e.into_inner()));
        };
        let user = self.user.clone();
        let uri = crate::available::join(db, path);
        let path = path.to_owned();
        let (chunks, size, pinned) = worker.call(move |ctx| {
            Box::pin(async move {
                let (snapshot, pinned) = match (scope, pin.and_then(|id| ctx.pins.get(id))) {
                    (Scope::Open(_), _) => (crate::txns::snapshot(ctx, scope, &user)?, None),
                    (Scope::Auto, Some(s)) => (s, None),
                    // The first read of this database, or the pin was
                    // dropped: this snapshot is the query's from now on.
                    (Scope::Auto, None) => {
                        let s = ctx.db.snapshot();
                        let id = ctx.pins.open(s.clone(), PinFor::Late);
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
                        let chunks =
                            crate::resources::fetch_xml(ctx, snapshot, scope, d.id, path).await?;
                        Ok((chunks, size, pinned))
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
        drop(first);
        // Where the document stands among the trees of the query: by
        // its address, whenever and on whichever thread it is read.
        let mark = TreeMark::at(self.under.named(&uri));
        let doc = crate::resources::decoded(&worker, chunks, uri)?.at(&mark);
        Ok((Arc::new(doc), size))
    }

    /// The query has ended, and only its result still reads documents:
    /// its snapshots are let go when that stops ([`PinFor::Results`]).
    pub(crate) fn only_results(&self) {
        let pins = self.pins.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for (db, pin) in pins {
            let _ = self.resources.call(&db, move |ctx| {
                Box::pin(async move {
                    ctx.pins.for_results(pin);
                    Ok(())
                })
            });
        }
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

/// Why the document `name`, which the query named `uri`, could not be
/// read late, as `fn:doc` reports it.
pub(crate) fn late_error(name: &str, uri: &str, e: &EngineError) -> DynamicError {
    match e.code {
        // As for a document named before the query ran: it is missing,
        // not XML, or the user may not read it.
        c if c == ErrorCode::RES0001 || c == ErrorCode::PERM0001 => crate::available::unavailable(
            format!("document {name:?} does not exist, is not XML, or you may not read it"),
        ),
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
