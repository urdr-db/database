//! Read documents, kept between requests (decision `document-cache`).
//!
//! A query or a transformation reads its documents before it runs: the
//! database's thread fetches their chunks and the caller's thread turns
//! them back into a tree ([`crate::doc_reads`]). For a document of 20 MB
//! that takes 0.1 to 0.3 s, about as long as parsing its text, and it was
//! paid again by every request that read the document. This cache keeps
//! the trees of the documents read last, so that the next request for the
//! same content finds its tree ready.
//!
//! **What a kept document is known by.** The database's incarnation
//! ([`crate::worker::Worker::incarnation`]) and the document's version,
//! which the catalog never gives to other content in that database:
//! storing a document again, even unchanged, or editing it gives it a new
//! version (its ID stays when it is edited, so that is not asked), and a
//! database dropped and created again has another incarnation. So a kept
//! tree is never the tree of other content, and nothing has to be told
//! when a document changes: the new version is simply not found here.
//! A document moved to another name keeps its version, so the tree's document
//! URI is compared too; after a move the tree is read again. A compaction
//! copies records as they are, so the kept trees stay right.
//!
//! **A request's own nodes.** A request does not get the kept tree
//! itself but the same document as a tree of its own
//! ([`StoredDocument::again`], which reads and copies nothing), made
//! with the trees of the documents it reads now, in path order
//! ([`crate::available::Got::decode`]). So the documents of one request
//! stand in path order as before, whichever of them were kept, and two
//! requests never share a node.
//!
//! **What is never kept.** A document read inside an open transaction,
//! which may hold content no one else sees and that a rollback takes back;
//! a document read in part for index hits (decision `partial-reads`); and
//! a document bigger than the whole cache.
//!
//! **Permissions.** The cache is asked only for a document the request's
//! own read has already found in the catalog, in a collection its user may
//! read, in its own snapshot: the checks run on every request, as before,
//! and only the fetching and decoding are skipped. A user who may not
//! read a document does not learn from the cache that it exists.
//!
//! **Memory.** The kept trees together stay under the size the server is
//! given (`[storage] document_cache`, `--document-cache`); the tree used
//! longest ago goes first. A tree's size is estimated from the document's
//! stored size and its number of nodes ([`estimate`]). A request holds
//! the trees it uses for as long as it runs, also when the cache has
//! dropped them, and they still count toward the request's memory limit
//! by their stored size, as before.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use urdr_nodestore::StoredDocument;

/// Bytes the read documents kept between requests may take when the
/// engine is not told otherwise: 256 MiB.
pub const DEFAULT_DOCUMENT_CACHE_BYTES: u64 = 256 << 20;

/// Bytes one node of a decoded document takes besides its record: 32 for
/// its links and 24 for its label, and a share of the lists that hold
/// them and of the document's names.
const NODE_BYTES: u64 = 64;

/// Bytes a kept document takes without its content.
const DOCUMENT_BYTES: u64 = 512;

/// How much memory the tree of a document of `stored` bytes takes,
/// roughly: its records as stored, and [`NODE_BYTES`] for each node.
pub(crate) fn estimate(stored: u64, doc: &StoredDocument) -> u64 {
    let nodes = u64::try_from(doc.node_count()).unwrap_or(u64::MAX);
    DOCUMENT_BYTES
        .saturating_add(stored)
        .saturating_add(nodes.saturating_mul(NODE_BYTES))
}

/// What a kept document is known by: its database's incarnation and its
/// version.
type Key = (u64, u64);

#[derive(Debug)]
struct Kept {
    doc: Arc<StoredDocument>,
    /// The document URI the tree was given.
    uri: Arc<str>,
    bytes: u64,
    /// When it was last used, as a count of uses of the cache.
    used: u64,
}

#[derive(Debug, Default)]
struct Inner {
    kept: HashMap<Key, Kept>,
    /// The kept documents by when they were last used, oldest first.
    order: BTreeMap<u64, Key>,
    bytes: u64,
    uses: u64,
}

impl Inner {
    fn tick(&mut self) -> u64 {
        self.uses += 1;
        self.uses
    }

    fn remove(&mut self, key: Key) {
        if let Some(old) = self.kept.remove(&key) {
            self.order.remove(&old.used);
            self.bytes = self.bytes.saturating_sub(old.bytes);
        }
    }
}

/// The read documents kept between requests, for every database of an
/// engine.
#[derive(Debug)]
pub(crate) struct DocCache {
    max: u64,
    inner: Mutex<Inner>,
}

impl DocCache {
    /// A cache that keeps up to `max` bytes of documents; none with 0.
    pub(crate) fn new(max: u64) -> Self {
        Self {
            max,
            inner: Mutex::new(Inner::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // The lists stay consistent at every step, so a panic of another
        // thread while it held the lock leaves them usable.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The most bytes the cache keeps.
    pub(crate) fn max(&self) -> u64 {
        self.max
    }

    /// The kept tree of the document with version `version` in the database
    /// `incarnation`, if it has the document URI `uri`: as it was read.
    /// A request does not use it as it is but as a tree of its own
    /// ([`StoredDocument::again`]).
    pub(crate) fn get(
        &self,
        incarnation: u64,
        version: u64,
        uri: &str,
    ) -> Option<Arc<StoredDocument>> {
        if self.max == 0 {
            return None;
        }
        let key = (incarnation, version);
        let mut inner = self.lock();
        let now = inner.tick();
        let kept = inner.kept.get_mut(&key)?;
        if &*kept.uri != uri {
            return None;
        }
        let before = std::mem::replace(&mut kept.used, now);
        let doc = Arc::clone(&kept.doc);
        inner.order.remove(&before);
        inner.order.insert(now, key);
        Some(doc)
    }

    /// Keeps `doc`, the whole document with version `version` in the database
    /// `incarnation`, read outside a transaction, whose tree takes about
    /// `bytes`. The documents used longest ago go until all fit; a
    /// document bigger than the cache is not kept.
    pub(crate) fn keep(
        &self,
        incarnation: u64,
        version: u64,
        uri: &str,
        doc: &Arc<StoredDocument>,
        bytes: u64,
    ) {
        if self.max == 0 || bytes > self.max || doc.is_partial() {
            return;
        }
        let key = (incarnation, version);
        let mut inner = self.lock();
        inner.remove(key);
        while inner.bytes.saturating_add(bytes) > self.max {
            let Some((_, oldest)) = inner.order.pop_first() else {
                break;
            };
            if let Some(old) = inner.kept.remove(&oldest) {
                inner.bytes = inner.bytes.saturating_sub(old.bytes);
            }
        }
        let used = inner.tick();
        inner.order.insert(used, key);
        inner.bytes = inner.bytes.saturating_add(bytes);
        inner.kept.insert(
            key,
            Kept {
                doc: Arc::clone(doc),
                uri: uri.into(),
                bytes,
                used,
            },
        );
    }

    /// Drops what is kept of the database `incarnation`: it was dropped
    /// or closed, so nothing asks for its documents again.
    pub(crate) fn forget(&self, incarnation: u64) {
        let mut inner = self.lock();
        let gone: Vec<Key> = inner
            .kept
            .keys()
            .filter(|k| k.0 == incarnation)
            .copied()
            .collect();
        for key in gone {
            inner.remove(key);
        }
    }

    /// How many documents are kept, and the bytes they are counted as.
    #[cfg(test)]
    pub(crate) fn held(&self) -> (usize, u64) {
        let inner = self.lock();
        (inner.kept.len(), inner.bytes)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;

    use super::*;
    use crate::StoreMode;
    use crate::resources::Resources;

    const A: &str = urdr_security::users::ADMIN_USER;

    /// Three small documents, read from a database.
    fn docs() -> (tempfile::TempDir, Vec<Arc<StoredDocument>>) {
        let dir = tempfile::tempdir().unwrap();
        let r = Resources::open(
            dir.path(),
            Arc::new(AccessControl::in_memory(
                ScramCredential::new("password", 4096).unwrap(),
            )),
            &crate::OpenOptions::default(),
        )
        .unwrap();
        r.create_database(A, "d").unwrap();
        r.create_collection(A, "d", "c").unwrap();
        let docs = ["a", "b", "c"]
            .iter()
            .map(|n| {
                let path = format!("c/{n}.xml");
                let xml = format!("<{n} x='1'>text</{n}>");
                r.store_document(A, "d", &path, StoreMode::Create, xml.into(), None)
                    .unwrap();
                r.document(A, "d", &path).unwrap()
            })
            .collect();
        (dir, docs)
    }

    #[test]
    fn a_kept_document_is_found_by_its_database_content_and_uri() {
        let (_dir, docs) = docs();
        let cache = DocCache::new(1 << 20);
        cache.keep(7, 1, "/d/c/a.xml", &docs[0], 1000);
        let found = cache.get(7, 1, "/d/c/a.xml").unwrap();
        assert!(Arc::ptr_eq(&found, &docs[0]));
        // Other content, another database, another name.
        assert!(cache.get(7, 2, "/d/c/a.xml").is_none());
        assert!(cache.get(8, 1, "/d/c/a.xml").is_none());
        assert!(cache.get(7, 1, "/d/c/moved.xml").is_none());
        assert_eq!(cache.held(), (1, 1000));
        // Kept again under its new name, it takes the old one's place.
        cache.keep(7, 1, "/d/c/moved.xml", &docs[0], 1200);
        assert!(cache.get(7, 1, "/d/c/a.xml").is_none());
        assert!(cache.get(7, 1, "/d/c/moved.xml").is_some());
        assert_eq!(cache.held(), (1, 1200));
    }

    #[test]
    fn the_document_used_longest_ago_goes_first() {
        let (_dir, docs) = docs();
        let cache = DocCache::new(2500);
        cache.keep(1, 1, "a", &docs[0], 1000);
        cache.keep(1, 2, "b", &docs[1], 1000);
        // `a` is used after `b`, so `b` goes when `c` needs the room.
        assert!(cache.get(1, 1, "a").is_some());
        cache.keep(1, 3, "c", &docs[2], 1000);
        assert!(cache.get(1, 2, "b").is_none());
        assert!(cache.get(1, 1, "a").is_some());
        assert!(cache.get(1, 3, "c").is_some());
        assert_eq!(cache.held(), (2, 2000));
        // One that needs all the room takes it.
        cache.keep(1, 2, "b", &docs[1], 2500);
        assert_eq!(cache.held(), (1, 2500));
        assert!(cache.get(1, 2, "b").is_some());
    }

    #[test]
    fn a_document_bigger_than_the_cache_is_not_kept() {
        let (_dir, docs) = docs();
        let cache = DocCache::new(2500);
        cache.keep(1, 1, "a", &docs[0], 1000);
        cache.keep(1, 2, "b", &docs[1], 2501);
        assert!(cache.get(1, 2, "b").is_none());
        // And it pushed nothing out.
        assert!(cache.get(1, 1, "a").is_some());
        let off = DocCache::new(0);
        off.keep(1, 1, "a", &docs[0], 0);
        assert!(off.get(1, 1, "a").is_none());
        assert_eq!(off.held(), (0, 0));
    }

    #[test]
    fn a_database_that_is_gone_is_forgotten() {
        let (_dir, docs) = docs();
        let cache = DocCache::new(1 << 20);
        cache.keep(1, 1, "a", &docs[0], 1000);
        cache.keep(1, 2, "b", &docs[1], 1000);
        cache.keep(2, 1, "a", &docs[2], 1000);
        cache.forget(1);
        assert!(cache.get(1, 1, "a").is_none());
        assert!(cache.get(1, 2, "b").is_none());
        assert!(cache.get(2, 1, "a").is_some());
        assert_eq!(cache.held(), (1, 1000));
    }

    #[test]
    fn the_estimate_counts_the_records_and_the_nodes() {
        let (_dir, docs) = docs();
        // A document node, an element, an attribute and a text node.
        assert_eq!(docs[0].node_count(), 4);
        assert_eq!(estimate(100, &docs[0]), 512 + 100 + 4 * 64);
    }

    // Through the engine: what requests see.

    use crate::{
        CancelToken, DocumentRef, Engine, Grant, OpenOptions, Privilege, QueryRequest, Session,
        TransformRequest,
    };

    const PASSWORD: &str = "a long enough password";

    /// An engine that keeps up to `max` bytes of read documents, with
    /// database `d` and collection `c`.
    fn engine(max: u64) -> (tempfile::TempDir, Engine) {
        let dir = tempfile::tempdir().unwrap();
        let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
        let engine = Engine::open_with_options(
            dir.path().join("db"),
            Arc::new(access),
            &OpenOptions {
                document_cache_bytes: max,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        let a = engine.session("admin");
        a.create_database("d").unwrap();
        a.create_collection("d", "c").unwrap();
        (dir, engine)
    }

    fn store(s: &Session, path: &str, xml: &str) {
        s.store_document("d", path, StoreMode::Upsert, xml.as_bytes().to_vec())
            .unwrap();
    }

    fn request(query: &str) -> QueryRequest {
        QueryRequest {
            query: query.into(),
            ..QueryRequest::default()
        }
    }

    fn items(r: Result<crate::Executed, crate::EngineError>) -> Result<Vec<String>, String> {
        r.map(|done| {
            done.items
                .map(|i| String::from_utf8(i.unwrap().data).unwrap())
                .collect()
        })
        .map_err(|e| e.code.to_string())
    }

    fn ask(s: &Session, q: &str) -> Result<Vec<String>, String> {
        items(s.execute_update(&request(q), &CancelToken::new()))
    }

    fn change(s: &Session, q: &str) {
        items(s.execute_update(&request(q), &CancelToken::new())).unwrap();
    }

    /// How many documents the engine keeps.
    fn kept(e: &Engine) -> usize {
        e.resources.documents.held().0
    }

    /// A collection that is read as the query comes to its documents
    /// (decision `collection-pieces`) and is larger than the cache fills
    /// it with its first documents and leaves them there, so the next
    /// query over it finds them.
    #[test]
    fn a_collection_larger_than_the_cache_keeps_its_first_documents() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        let mut n = 1_u64;
        for d in 0..40 {
            let words: Vec<String> = (0..4000)
                .map(|_| {
                    // Words that do not compress well.
                    n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    format!("{:x}", n >> 24)
                })
                .collect();
            store(
                &s,
                &format!("c/{d:02}.xml"),
                &format!("<a>{}</a>", words.join(" ")),
            );
        }
        let uris = || {
            let inner = e.resources.documents.lock();
            let mut uris: Vec<String> = inner.kept.values().map(|k| k.uri.to_string()).collect();
            uris.sort();
            uris
        };
        let query = "count(for $d in collection('d/c') return string-length($d))";
        assert_eq!(ask(&s, query).unwrap(), ["40"]);
        let first = uris();
        assert!((2..40).contains(&first.len()), "{first:?}");
        assert!(first[0].ends_with("00.xml"), "{first:?}");
        assert_eq!(ask(&s, query).unwrap(), ["40"]);
        assert_eq!(uris(), first);
    }

    /// Reads the whole document. A path from `doc()` that an index can
    /// answer reads the document in part instead (decision
    /// `partial-reads`), and such a read is not kept.
    const A_TEXT: &str = "string(doc('/d/c/a.xml'))";

    #[test]
    fn a_document_is_read_once_for_many_requests() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        store(&s, "c/b.xml", "<b>two</b>");
        assert_eq!(kept(&e), 0, "storing keeps nothing");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        assert_eq!(kept(&e), 1);
        // By `fn:doc`, as the context document and through its
        // collection: the same kept tree each time.
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        let context = QueryRequest {
            context: Some(DocumentRef {
                database: "d".into(),
                path: "c/a.xml".into(),
            }),
            ..request("string(/)")
        };
        let got = items(s.execute_update(&context, &CancelToken::new())).unwrap();
        assert_eq!(got, ["one"]);
        assert_eq!(kept(&e), 1);
        let all = "collection('/d/c') ! string(.)";
        assert_eq!(ask(&s, all).unwrap(), ["one", "two"]);
        assert_eq!(kept(&e), 2);
        assert_eq!(ask(&s, all).unwrap(), ["one", "two"]);
        assert_eq!(
            ask(&s, "document-uri(doc('/d/c/a.xml'))").unwrap(),
            ask(&s, "document-uri(collection('/d/c')[a])").unwrap()
        );
        assert_eq!(kept(&e), 2);
    }

    #[test]
    fn with_no_room_nothing_is_kept() {
        let (_dir, e) = engine(0);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        assert_eq!(kept(&e), 0);
    }

    /// The nodes of the documents of one request stand in path order,
    /// whichever of the documents an earlier request read, and in
    /// whatever order: a union sorts its nodes into document order.
    #[test]
    fn kept_and_read_documents_stand_in_path_order() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        for (path, text) in [("c/a.xml", "a"), ("c/b.xml", "b"), ("c/z.xml", "z")] {
            store(&s, path, &format!("<r>{text}</r>"));
        }
        let all = "(doc('/d/c/z.xml') | doc('/d/c/b.xml') | doc('/d/c/a.xml')) ! string(.)";
        // The last and the middle one are kept first, then all are asked
        // for: the first is read now.
        assert_eq!(ask(&s, "string(doc('/d/c/z.xml'))").unwrap(), ["z"]);
        assert_eq!(ask(&s, "string(doc('/d/c/b.xml'))").unwrap(), ["b"]);
        assert_eq!(kept(&e), 2);
        assert_eq!(ask(&s, all).unwrap(), ["a", "b", "z"]);
        assert_eq!(kept(&e), 3);
        // The middle one is stored again, so it is the one read last.
        store(&s, "c/b.xml", "<r>B</r>");
        assert_eq!(ask(&s, all).unwrap(), ["a", "B", "z"]);
        assert_eq!(ask(&s, all).unwrap(), ["a", "B", "z"]);
        let whole = "(collection('/d/c') ! (.//r/self::node())) ! string(.)";
        assert_eq!(ask(&s, whole).unwrap(), ["a", "B", "z"]);
    }

    /// Each request has nodes of its own: a document is the same node
    /// throughout one request, kept or not.
    #[test]
    fn a_kept_document_is_one_node_in_a_request() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        let same = "doc('/d/c/a.xml') is collection('/d/c')[1], \
                    count(doc('/d/c/a.xml') | collection('/d/c')), \
                    string(doc('/d/c/a.xml'))";
        assert_eq!(ask(&s, same).unwrap(), ["true", "1", "one"]);
        assert_eq!(kept(&e), 1);
        assert_eq!(ask(&s, same).unwrap(), ["true", "1", "one"]);
    }

    #[test]
    fn a_document_stored_again_is_read_again() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        store(&s, "c/a.xml", "<a>two</a>");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["two"]);
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["two"]);
        // Changed by a query, which reads the kept tree to build the new
        // version from.
        change(&s, "replace value of node doc('/d/c/a.xml')/a with 'three'");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["three"]);
        change(&s, "insert node <b/> into doc('/d/c/a.xml')/a");
        assert_eq!(
            ask(&s, "doc('/d/c/a.xml')/a/(string(), count(b))").unwrap(),
            ["three", "1"]
        );
        // Deleted: not there, though its tree may still be kept.
        s.delete_document("d", "c/a.xml").unwrap();
        assert_eq!(ask(&s, A_TEXT).unwrap_err(), "err:FODC0002");
        assert_eq!(ask(&s, "count(collection('/d/c'))").unwrap(), ["0"]);
    }

    #[test]
    fn a_renamed_document_has_its_new_address() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        let uri = |path: &str| ask(&s, &format!("document-uri(doc('/d/c/{path}'))")).unwrap();
        assert_eq!(uri("a.xml"), ["/d/c/a.xml"]);
        assert_eq!(kept(&e), 1);
        change(&s, "urdr:rename-document('/d/c/a.xml', '/d/c/z.xml')");
        // The same content under another name: its tree says the new one,
        // and takes the place of the tree that said the old one.
        assert_eq!(uri("z.xml"), ["/d/c/z.xml"]);
        assert_eq!(kept(&e), 1);
        assert_eq!(
            ask(&s, "doc('/d/c/z.xml')/a/(string(), base-uri())").unwrap(),
            ["one", "/d/c/z.xml"]
        );
        assert_eq!(ask(&s, A_TEXT).unwrap_err(), "err:FODC0002");
    }

    #[test]
    fn a_database_made_again_gives_its_own_documents() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        assert_eq!(kept(&e), 1);
        s.drop_database("d").unwrap();
        assert_eq!(kept(&e), 0, "a dropped database's documents go");
        s.create_database("d").unwrap();
        s.create_collection("d", "c").unwrap();
        // The new database gives its first document the ID the old one
        // gave: only the incarnation tells them apart.
        store(&s, "c/a.xml", "<a>another</a>");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["another"]);
    }

    #[test]
    fn a_transaction_reads_what_it_holds_and_keeps_none_of_it() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        assert_eq!(kept(&e), 1);
        let t = s.begin("d").unwrap();
        let t_ask = |q: &str| items(t.execute(&request(q), &CancelToken::new())).unwrap();
        // Before it changes anything it reads for itself, too.
        assert_eq!(t_ask(A_TEXT), ["one"]);
        t.store_document("c/a.xml", StoreMode::Upsert, b"<a>mine</a>".to_vec())
            .unwrap();
        t.store_document("c/new.xml", StoreMode::Upsert, b"<n>new</n>".to_vec())
            .unwrap();
        assert_eq!(t_ask(A_TEXT), ["mine"]);
        assert_eq!(t_ask("string(doc('/d/c/new.xml'))"), ["new"]);
        assert_eq!(kept(&e), 1, "nothing a transaction read is kept");
        // Everyone else still has the old content.
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        t.rollback().unwrap();
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        assert_eq!(ask(&s, "doc('/d/c/new.xml')").unwrap_err(), "err:FODC0002");
        // A document stored after the rollback is not mistaken for what
        // the transaction held.
        store(&s, "c/new.xml", "<n>later</n>");
        assert_eq!(ask(&s, "string(doc('/d/c/new.xml'))").unwrap(), ["later"]);
        let t = s.begin("d").unwrap();
        t.store_document("c/a.xml", StoreMode::Upsert, b"<a>two</a>".to_vec())
            .unwrap();
        t.commit().unwrap();
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["two"]);
    }

    #[test]
    fn a_kept_document_is_only_for_those_who_may_read_it() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        s.create_collection("d", "open").unwrap();
        store(&s, "c/a.xml", "<a>secret</a>");
        store(&s, "open/o.xml", "<o>open</o>");
        s.create_user("reader", PASSWORD).unwrap();
        s.grant_user(
            "reader",
            Grant::Collection {
                database: "d".into(),
                collection: "open".into(),
                privilege: Privilege::Read,
            },
        )
        .unwrap();
        // The administrator's reads keep both documents.
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["secret"]);
        assert_eq!(ask(&s, "string(doc('/d/open/o.xml'))").unwrap(), ["open"]);
        assert_eq!(kept(&e), 2);
        let r = e.session("reader");
        assert_eq!(ask(&r, "string(doc('/d/open/o.xml'))").unwrap(), ["open"]);
        // As if it did not exist, kept or not.
        assert_eq!(ask(&r, A_TEXT).unwrap_err(), "err:FODC0002");
        assert_eq!(ask(&r, "doc-available('/d/c/a.xml')").unwrap(), ["false"]);
        assert_eq!(
            ask(&r, "count(collection('/d/c'))").unwrap_err(),
            "err:FODC0002"
        );
        let context = QueryRequest {
            context: Some(DocumentRef {
                database: "d".into(),
                path: "c/a.xml".into(),
            }),
            ..request("string(/)")
        };
        let refused = items(r.execute_update(&context, &CancelToken::new()));
        assert_eq!(refused.unwrap_err(), "urdr:PERM0001");
        // A grant taken away takes the kept document away with it.
        s.revoke_user(
            "reader",
            &Grant::Collection {
                database: "d".into(),
                collection: "open".into(),
                privilege: Privilege::Read,
            },
        )
        .unwrap();
        assert_eq!(ask(&r, "doc('/d/open/o.xml')").unwrap_err(), "err:FODC0002");
    }

    #[test]
    fn a_compaction_leaves_the_kept_documents_right() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one<b/></a>");
        store(&s, "c/b.xml", "<b>two</b>");
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        s.delete_document("d", "c/b.xml").unwrap();
        s.compact_database("d").unwrap();
        assert_eq!(kept(&e), 1);
        assert_eq!(ask(&s, A_TEXT).unwrap(), ["one"]);
        // And a change built on the kept tree is stored right.
        change(&s, "delete node doc('/d/c/a.xml')/a/b");
        assert_eq!(
            ask(&s, "doc('/d/c/a.xml')/a/(string(), count(b))").unwrap(),
            ["one", "0"]
        );
    }

    #[test]
    fn a_transformation_uses_the_kept_source() {
        let (_dir, e) = engine(1 << 20);
        let s = e.session("admin");
        store(&s, "c/a.xml", "<a>one</a>");
        store(
            &s,
            "c/s.xsl",
            "<xsl:stylesheet version='3.0'              xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>             <xsl:template match='a'><out><xsl:value-of select='.'/>             <xsl:value-of select=\"doc('b.xml')/b\"/></out></xsl:template>             </xsl:stylesheet>",
        );
        store(&s, "c/b.xml", "<b>!</b>");
        let run = || {
            let at = |path: &str| DocumentRef {
                database: "d".into(),
                path: path.into(),
            };
            let out = s
                .transform(
                    &TransformRequest {
                        stylesheet: at("c/s.xsl"),
                        source: Some(at("c/a.xml")),
                        ..TransformRequest::default()
                    },
                    &CancelToken::new(),
                )
                .unwrap();
            String::from_utf8(out.principal.data).unwrap()
        };
        let first = run();
        assert!(first.ends_with("<out>one!</out>"), "{first}");
        // The source and the document the stylesheet reads.
        assert_eq!(kept(&e), 2);
        assert_eq!(run(), first);
        assert_eq!(kept(&e), 2);
        store(&s, "c/a.xml", "<a>two</a>");
        assert!(run().ends_with("<out>two!</out>"));
    }

    #[test]
    fn the_documents_used_last_stay_within_the_room() {
        // Room for about two of these documents.
        let text = "x".repeat(4000);
        let (_dir, e) = engine(11_000);
        let s = e.session("admin");
        for n in ["a", "b", "c"] {
            store(&s, &format!("c/{n}.xml"), &format!("<{n}>{text}</{n}>"));
        }
        let len = |n: &str| ask(&s, &format!("string-length(doc('/d/c/{n}.xml'))")).unwrap();
        for n in ["a", "b", "c", "a", "c", "b"] {
            assert_eq!(len(n), ["4000"]);
            let (count, bytes) = e.resources.documents.held();
            assert!(
                count <= 2 && bytes <= 11_000,
                "{count} documents, {bytes} bytes"
            );
        }
        assert_eq!(kept(&e), 2);
    }
}
