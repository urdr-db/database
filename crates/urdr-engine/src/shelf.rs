//! Documents a query holds without having them in memory (decision
//! `documents-put-back`).
//!
//! A query that sorts or returns the documents of a large collection
//! holds a node of each at the same time. While they fit in the query's
//! memory limit it simply has their trees ([`crate::pieces`]). A document
//! that no longer fits goes on the *shelf*: the query gets a
//! [`Shelved`] tree, which knows the document's place in the collection
//! and its identity, and nothing of its content. Whoever asks it for a
//! node reads the document back; the documents used longest ago are put
//! back when the shelf's share of the memory is full. So such a query
//! gets slower and does not fail.
//!
//! A document read back is the same tree: its nodes have the same keys,
//! since the stored records are the same, and it stands under the same
//! mark. A document the query already has as a whole tree may be on the
//! shelf too; the nodes of both are the same nodes.
//!
//! **Errors.** The methods of a tree cannot fail, but reading a document
//! back can: the disk may fail. The tree then answers as if it had
//! nothing below or beside the node, which ends every walk, and the
//! query is stopped with the error ([`Pieces::failed`]), which the
//! engine looks at before it gives any result.

use std::cmp::Ordering as Order;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock, Weak};

use urdr_nodestore::StoredDocument;
use urdr_xdm::{
    NodeKey, NodeKind, Place, QName, Scan, TreeId, TreeMark, TreeSource, UnparsedEntity,
};
use urdr_xq_exec::Reservation;

use crate::pieces::Pieces;

/// A document as it was read back: its tree, and what it counts.
pub(crate) struct Loaded {
    pub(crate) tree: Arc<StoredDocument>,
    /// `None` for a document that does not fit on the shelf even alone,
    /// or that the query has as a whole tree anyway.
    pub(crate) _counted: Option<Reservation>,
}

/// A document of a collection that is read back whenever a node of it is
/// looked at and it is not in memory.
pub(crate) struct Shelved {
    me: Weak<Shelved>,
    pieces: Arc<Pieces>,
    /// Which document of `pieces`.
    at: usize,
    mark: TreeMark,
    loaded: RwLock<Option<Loaded>>,
    /// Whether it was looked at since the shelf last passed over it.
    used: AtomicBool,
}

impl std::fmt::Debug for Shelved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shelved")
            .field("document", &self.at)
            .finish_non_exhaustive()
    }
}

impl Shelved {
    pub(crate) fn new(pieces: Arc<Pieces>, at: usize, mark: TreeMark) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: Weak::clone(me),
            pieces,
            at,
            mark,
            loaded: RwLock::new(None),
            used: AtomicBool::new(false),
        })
    }

    /// What `f` gives for the document, read back if it is not in memory;
    /// `missing` if that fails.
    ///
    /// `f` must not ask this tree for anything: it runs under its lock.
    pub(crate) fn with<R>(&self, missing: R, f: impl FnOnce(&StoredDocument) -> R) -> R {
        {
            let loaded = self.loaded.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(loaded) = &*loaded {
                self.used.store(true, Ordering::Relaxed);
                return f(&loaded.tree);
            }
        }
        match self.load() {
            Some(tree) => f(&tree),
            None => missing,
        }
    }

    /// The document's tree, read back if it is not in memory. For work
    /// that calls back into the query, which must not run under the lock.
    fn tree(&self) -> Option<Arc<StoredDocument>> {
        {
            let loaded = self.loaded.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(loaded) = &*loaded {
                self.used.store(true, Ordering::Relaxed);
                return Some(Arc::clone(&loaded.tree));
            }
        }
        self.load()
    }

    #[cold]
    fn load(&self) -> Option<Arc<StoredDocument>> {
        let mut loaded = self.loaded.write().unwrap_or_else(PoisonError::into_inner);
        self.used.store(true, Ordering::Relaxed);
        // Another thread may have read it while this one waited.
        if let Some(loaded) = &*loaded {
            return Some(Arc::clone(&loaded.tree));
        }
        if self.pieces.failed().is_some() {
            return None;
        }
        match self.pieces.read_back(self.at, &self.me) {
            Ok(read) => {
                let tree = Arc::clone(&read.tree);
                *loaded = Some(read);
                Some(tree)
            }
            Err(e) => {
                self.pieces.fail(e);
                None
            }
        }
    }

    /// Puts `read` in memory for it, unless it is there.
    pub(crate) fn put(&self, read: Loaded) {
        let mut loaded = self.loaded.write().unwrap_or_else(PoisonError::into_inner);
        if loaded.is_none() {
            *loaded = Some(read);
        }
        self.used.store(true, Ordering::Relaxed);
    }
}

/// The shelved documents that are in memory, in the order they came.
#[derive(Default)]
pub(crate) struct Shelf(VecDeque<Weak<Shelved>>);

impl Shelf {
    pub(crate) fn push(&mut self, doc: Weak<Shelved>) {
        self.0.push_back(doc);
    }

    /// Takes the tree of the document that was looked at longest ago, as
    /// far as the shelf knows, and leaves the document without it. `None`
    /// when no document but those being read is in memory.
    ///
    /// The caller drops the tree when it holds no lock.
    pub(crate) fn put_one_back(&mut self) -> Option<Loaded> {
        // Each is passed over once if it was looked at.
        for _ in 0..self.0.len() * 2 {
            let first = self.0.pop_front()?;
            let Some(doc) = first.upgrade() else {
                continue;
            };
            if doc.used.swap(false, Ordering::Relaxed) {
                self.0.push_back(first);
                continue;
            }
            // One whose lock is taken is being looked at or read. Dropping
            // `doc` here may drop the last handle, which holds no lock
            // the caller has.
            match doc.loaded.try_write() {
                Ok(mut loaded) => {
                    if let Some(tree) = loaded.take() {
                        return Some(tree);
                    }
                }
                Err(_) => self.0.push_back(first),
            }
        }
        None
    }
}

impl TreeSource for Shelved {
    fn tree_id(&self) -> TreeId {
        self.mark.id()
    }

    fn place(&self) -> Option<&Place> {
        self.mark.place()
    }

    fn root(&self) -> NodeKey {
        NodeKey(0)
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        self.with(NodeKind::Text, |d| d.kind(node))
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        self.with(None, |d| d.name(node))
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.with(None, |d| d.parent(node))
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.with(None, |d| d.first_child(node))
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.with(None, |d| d.next_sibling(node))
    }

    fn links_backward(&self) -> bool {
        self.with(false, StoredDocument::links_backward)
    }

    fn previous_in_order(&self, node: NodeKey) -> Option<NodeKey> {
        self.with(None, |d| d.previous_in_order(node))
    }

    fn scans(&self) -> bool {
        true
    }

    fn next_below(
        &self,
        origin: NodeKey,
        after: NodeKey,
        kind: Option<NodeKind>,
        namespace: Option<&str>,
        local: Option<&str>,
        limit: usize,
    ) -> Scan {
        self.with(Scan::End, |d| {
            d.next_below(origin, after, kind, namespace, local, limit)
        })
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.with(None, |d| d.first_attribute(node))
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.with(None, |d| d.next_attribute(node))
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.with(Vec::new(), |d| d.in_scope_namespaces(node))
    }

    fn each_in_scope_namespace(&self, node: NodeKey, visit: &mut dyn FnMut(&str, &str) -> bool) {
        // Not under the lock: `visit` is the query's.
        if let Some(tree) = self.tree() {
            tree.each_in_scope_namespace(node, visit);
        }
    }

    fn declares_namespaces(&self, node: NodeKey) -> bool {
        self.with(true, |d| d.declares_namespaces(node))
    }

    fn string_value(&self, node: NodeKey) -> String {
        self.with(String::new(), |d| d.string_value(node))
    }

    fn base_uri(&self, _node: NodeKey) -> Option<Arc<str>> {
        Some(self.pieces.uri(self.at))
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        (node == self.root()).then(|| self.pieces.uri(self.at))
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Order {
        // As a stored document orders its nodes: without reading it.
        a.0.cmp(&b.0)
    }

    fn is_id(&self, node: NodeKey) -> bool {
        self.with(false, |d| d.is_id(node))
    }

    fn unparsed_entity(&self, node: NodeKey, name: &str) -> Option<UnparsedEntity> {
        self.with(None, |d| d.unparsed_entity(node, name))
    }

    fn unparsed_entities(&self, node: NodeKey) -> Vec<(Arc<str>, UnparsedEntity)> {
        self.with(Vec::new(), |d| d.unparsed_entities(node))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::time::Duration;

    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;

    use super::*;
    use crate::{CancelToken, Engine, QueryLimits, QueryRequest, StoreMode};

    type Items = Box<dyn Iterator<Item = Result<crate::SerializedItem, crate::EngineError>> + Send>;

    const DOCS: usize = 30;

    /// An engine whose queries may hold a few of the documents of
    /// collection `d/c`.
    fn engine() -> (tempfile::TempDir, Engine) {
        let dir = tempfile::tempdir().unwrap();
        let access = AccessControl::in_memory(ScramCredential::new("a password", 4096).unwrap());
        // Without a cache of read documents, which would have them all.
        let options = crate::OpenOptions {
            document_cache_bytes: 0,
            ..crate::OpenOptions::default()
        };
        let engine = Engine::open_with_options(dir.path().join("db"), Arc::new(access), &options)
            .unwrap()
            .with_limits(QueryLimits {
                memory: Some(400_000),
                ..QueryLimits::default()
            });
        let a = engine.session("admin");
        a.create_database("d").unwrap();
        a.create_collection("d", "c").unwrap();
        for n in 0..DOCS {
            a.store_document("d", &path(n), StoreMode::Create, text(n).into_bytes())
                .unwrap();
        }
        (dir, engine)
    }

    fn path(n: usize) -> String {
        format!("c/{n:02}.xml")
    }

    fn text(n: usize) -> String {
        let words: Vec<String> = (0..1000)
            .map(|w| format!("<w>{:x}</w>", (n * 1000 + w) * 2_654_435_761 % 99_999_989))
            .collect();
        format!("<doc n=\"{n}\">{}</doc>", words.concat())
    }

    /// The result of a query that holds every document, not read yet.
    fn result(e: &Engine) -> Items {
        let request = QueryRequest {
            query: "reverse(collection('d/c'))".into(),
            ..QueryRequest::default()
        };
        e.session("admin")
            .execute(&request, &CancelToken::new())
            .unwrap()
    }

    /// Reads `items` from document `next` down: each is the whole
    /// document. Gives the error the result ends with, if it does.
    fn read(items: Items, mut next: usize) -> Option<crate::EngineError> {
        for item in items {
            match item {
                Ok(item) => {
                    next -= 1;
                    assert_eq!(String::from_utf8(item.data).unwrap(), text(next));
                }
                Err(e) => return Some(e),
            }
        }
        assert_eq!(next, 0, "the result ended early");
        None
    }

    #[test]
    fn a_result_reads_the_documents_it_put_back() {
        let (_dir, e) = engine();
        let items = result(&e);
        // A change made meanwhile is not seen: the snapshot is kept.
        let a = e.session("admin");
        a.store_document("d", &path(1), StoreMode::Upsert, b"<other/>".to_vec())
            .unwrap();
        a.delete_document("d", &path(2)).unwrap();
        assert!(read(items, DOCS).is_none());
    }

    #[test]
    fn a_result_whose_documents_are_gone_ends_with_an_error() {
        let (_dir, e) = engine();
        let items = result(&e);
        e.session("admin").drop_database("d").unwrap();
        assert!(read(items, DOCS).is_some());
    }

    #[test]
    fn a_result_no_one_reads_on_lets_a_compaction_run() {
        let (_dir, e) = engine();
        let items = result(&e);
        let idle = |idle: Duration| {
            e.resources
                .call("d", move |ctx| {
                    Box::pin(async move {
                        ctx.pins.expire_idle(idle);
                        Ok(ctx.pins.none_for(crate::late::PinFor::Results))
                    })
                })
                .unwrap()
        };
        assert!(!idle(Duration::from_secs(300)));
        assert!(idle(Duration::ZERO));
        let a = e.session("admin");
        assert!(a.compact_database("d").unwrap().records > 0);
        assert!(read(items, DOCS).is_some());
        // The next query has a snapshot of its own.
        assert!(read(result(&e), DOCS).is_none());
    }

    #[test]
    fn a_result_that_was_read_or_dropped_leaves_no_snapshot() {
        let (_dir, e) = engine();
        assert!(read(result(&e), DOCS).is_none());
        drop(result(&e));
        assert!(e.session("admin").compact_database("d").unwrap().records > 0);
    }
}
