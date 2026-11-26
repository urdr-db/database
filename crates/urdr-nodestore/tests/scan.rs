//! The descendants of a node of a stored document, read from its list of
//! nodes (`TreeSource::next_below`): the same nodes, in the same order, as
//! going from link to link gives, for a document read whole and for one
//! read in part.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cmp::Ordering;
use std::path::Path;
use std::sync::Arc;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, OrdPath, StoredDocument};
use urdr_sim::Sim;
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeKey, NodeKind, QName, Scan, TreeId, TreeSource};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/fixtures")
            .join(name),
    )
    .unwrap()
}

/// Attributes, text, comments, processing instructions, entity markers
/// and elements of other names lie between the elements asked for;
/// names differ by prefix, by namespace and by local name.
const SMALL: &str = "<?xml version=\"1.0\"?>\n<!DOCTYPE a [<!ENTITY e \"ent\">]>\n<?b before?>\
     <a xmlns:p='u' xmlns:q='u' x='1'>t&e;<b y='2'><p:b/><!--c--><b>u&e;<q:b z='3'/></b></b>\
     <c><b/><?b d?><?other d?></c><p:b>v</p:b><b/></a><!-- after -->";

/// Stores the documents and runs `f` with the store and each of them
/// read whole.
fn with_docs(
    docs: &[Vec<u8>],
    f: impl AsyncFnOnce(&Database<urdr_sim::SimFs>, &NodeStore<urdr_sim::SimFs>, &[StoredDocument]),
) {
    let sim = Sim::new(7);
    let fs = sim.fs();
    let config = DbConfig {
        buffer: BufferConfig {
            capacity: 256,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 4 * 1024 * 1024,
        },
    };
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"nodestore-scan!!", config)
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            for (i, x) in docs.iter().enumerate() {
                store.store_xml(&txn, i as u64 + 1, x).await.unwrap();
            }
            txn.commit().await.unwrap();
            let snap = db.snapshot();
            let mut full = Vec::new();
            for i in 1..=docs.len() as u64 {
                full.push(store.read(&snap, i).await.unwrap().unwrap());
            }
            f(&db, &store, &full).await;
        })
        .unwrap();
}

/// A stored document that answers `next_below` as a source does that
/// has only its links: with the default of [`TreeSource`].
#[derive(Debug)]
struct Linked<'a>(&'a StoredDocument);

impl TreeSource for Linked<'_> {
    fn tree_id(&self) -> TreeId {
        self.0.tree_id()
    }
    fn kind(&self, node: NodeKey) -> NodeKind {
        self.0.kind(node)
    }
    fn name(&self, node: NodeKey) -> Option<QName> {
        self.0.name(node)
    }
    fn string_value(&self, node: NodeKey) -> String {
        self.0.string_value(node)
    }
    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.parent(node)
    }
    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.first_child(node)
    }
    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.next_sibling(node)
    }
    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.first_attribute(node)
    }
    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.next_attribute(node)
    }
    fn root(&self) -> NodeKey {
        self.0.root()
    }
    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.0.in_scope_namespaces(node)
    }
    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.0.base_uri(node)
    }
    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.0.document_uri(node)
    }
    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.0.compare(a, b)
    }
}

type Name<'a> = (Option<&'a str>, Option<&'a str>);

/// Every answer of `next_below` for `origin`, asked from each answer and
/// each pause on.
fn scanned(
    t: &dyn TreeSource,
    origin: NodeKey,
    kind: Option<NodeKind>,
    name: Name<'_>,
    limit: usize,
) -> Vec<NodeKey> {
    let mut found = Vec::new();
    let mut after = origin;
    loop {
        match t.next_below(origin, after, kind, name.0, name.1, limit) {
            Scan::Found(next) => {
                assert!(next.0 > after.0, "an answer lies further on");
                found.push(next);
                after = next;
            }
            Scan::Paused(at) => {
                assert!(at.0 > after.0, "a pause goes forward");
                after = at;
            }
            Scan::End => return found,
        }
    }
}

const KINDS: [Option<NodeKind>; 8] = [
    None,
    Some(NodeKind::Element),
    Some(NodeKind::Text),
    Some(NodeKind::Comment),
    Some(NodeKind::ProcessingInstruction),
    Some(NodeKind::Attribute),
    Some(NodeKind::Namespace),
    Some(NodeKind::Document),
];

/// Compares the scan of `doc` with the walk from link to link, for the
/// origins `origins`, every kind, the names `names` and the limits
/// `limits`. Returns how many nodes the scans found in all.
fn check(
    doc: &StoredDocument,
    origins: impl Iterator<Item = usize>,
    names: &[Name<'_>],
    limits: &[usize],
) -> usize {
    assert!(doc.scans());
    let linked = Linked(doc);
    assert!(!linked.scans());
    let mut total = 0;
    for origin in origins {
        let origin = NodeKey(origin as u64);
        for kind in KINDS {
            for &name in names {
                // An attribute has nothing below it; the walk from link
                // to link is not asked from one (it would leave it).
                let expected = if doc.kind(origin) == NodeKind::Attribute
                    || matches!(
                        kind,
                        Some(NodeKind::Attribute | NodeKind::Namespace | NodeKind::Document)
                    ) {
                    Vec::new()
                } else {
                    scanned(&linked, origin, kind, name, 1000)
                };
                for &limit in limits {
                    assert_eq!(
                        scanned(doc, origin, kind, name, limit),
                        expected,
                        "{origin:?} {kind:?} {name:?} limit {limit}"
                    );
                }
                total += expected.len();
            }
        }
    }
    total
}

const NAMES: [Name<'static>; 9] = [
    (None, None),
    (Some(""), Some("b")),
    (Some("u"), Some("b")),
    (None, Some("b")),
    (Some("u"), None),
    (Some(""), None),
    (Some("u"), Some("c")),
    (None, Some("other")),
    (Some(""), Some("no-such-name")),
];

#[test]
fn the_next_node_below_is_read_from_the_list() {
    with_docs(&[SMALL.as_bytes().to_vec()], async |_, _, full| {
        let doc = &full[0];
        let found = check(doc, 0..doc.node_count(), &NAMES, &[0, 1, 2, 3, 1000]);
        assert!(found > 100, "{found}");
        // What the document holds, so that the comparison is of something:
        // four `b` in no namespace, three in `u`, two targets `b`.
        let root = doc.root();
        let count = |kind, name| scanned(doc, root, Some(kind), name, 4).len();
        assert_eq!(count(NodeKind::Element, (Some(""), Some("b"))), 4);
        assert_eq!(count(NodeKind::Element, (Some("u"), Some("b"))), 3);
        assert_eq!(count(NodeKind::Element, (None, Some("b"))), 7);
        assert_eq!(count(NodeKind::ProcessingInstruction, (None, Some("b"))), 2);
        assert_eq!(
            count(NodeKind::ProcessingInstruction, (Some("u"), Some("b"))),
            0
        );
        assert_eq!(count(NodeKind::ProcessingInstruction, (None, None)), 3);
        assert_eq!(count(NodeKind::Comment, (None, None)), 2);
        // A key of no node finds nothing.
        let none =
            |origin, after| doc.next_below(NodeKey(origin), NodeKey(after), None, None, None, 9);
        assert_eq!(none(999, 999), Scan::End);
        assert_eq!(none(0, 999), Scan::End);
        assert_eq!(none(u64::MAX, 0), Scan::End);
    });
}

#[test]
fn a_long_document_is_scanned_as_it_is_walked() {
    let docs = [
        fixture("haller1_0001-0017.xml"),
        fixture("Sermo_de_die_iudicii.xml"),
    ];
    with_docs(&docs, async |_, _, full| {
        for doc in full {
            // The names of its first elements, with and without their
            // namespace.
            let mut names: Vec<(String, String)> = Vec::new();
            for n in 0..doc.node_count().min(400) {
                let k = NodeKey(n as u64);
                if doc.kind(k) == NodeKind::Element
                    && let Some(q) = doc.name(k)
                {
                    let name = (
                        q.namespace().unwrap_or("").to_owned(),
                        q.local_name().to_owned(),
                    );
                    if !names.contains(&name) && names.len() < 6 {
                        names.push(name);
                    }
                }
            }
            assert!(names.len() >= 4, "{names:?}");
            let mut asked: Vec<Name<'_>> = vec![(None, None)];
            for (ns, local) in &names {
                asked.push((Some(ns), Some(local)));
                asked.push((None, Some(local)));
            }
            let count = doc.node_count();
            assert!(count > 500, "{count}");
            let found = check(doc, (0..count).step_by(17), &asked, &[1, 7, 1024]);
            assert!(found > 1000, "{found}");
        }
    });
}

#[test]
fn a_document_read_in_part_is_scanned_as_it_is_walked() {
    let docs = [
        SMALL.as_bytes().to_vec(),
        fixture("Sermo_de_die_iudicii.xml"),
    ];
    with_docs(&docs, async |db, store, full| {
        let snap = db.snapshot();
        for (i, doc) in full.iter().enumerate() {
            let labels: Vec<OrdPath> = (0..doc.node_count())
                .filter_map(|n| doc.label(NodeKey(n as u64)).cloned())
                .collect();
            let step = if i == 0 { 1 } else { labels.len() / 23 };
            for (n, target) in labels.iter().enumerate().step_by(step.max(1)) {
                // One target, and three spread over the document.
                let mut targets = vec![target.clone()];
                if n % 2 == 0 {
                    targets.push(labels[(n * 7 + 5) % labels.len()].clone());
                    targets.push(labels[(n * 11 + 3) % labels.len()].clone());
                }
                let part = store
                    .read_partial(&snap, i as u64 + 1, &targets)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(part.is_partial());
                let names: &[Name<'_>] = if i == 0 {
                    &NAMES
                } else {
                    &[(None, None), (None, Some("l")), (None, Some("p"))]
                };
                check(&part, 0..part.node_count(), names, &[1, 3, 1000]);
            }
        }
    });
}
