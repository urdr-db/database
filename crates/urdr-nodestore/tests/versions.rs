//! New versions of stored documents (U-03): random edits keep the labels
//! of surviving nodes, give new nodes labels that no version used before,
//! keep byte order equal to document order and round-trip exactly
//! (invariant 21); a crash while a new version is written leaves the old
//! version or the new one, never a mix.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, NodeStoreError, OrdPath, StoredDocument};
use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xml_parse::{Event, ParseOptions, parse_to_events};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-vers!!";

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 256,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 4 * 1024 * 1024,
        },
    }
}

fn events(xml: &str) -> Vec<Event> {
    parse_to_events(xml.as_bytes(), ParseOptions::default()).unwrap()
}

/// A node of the reference model, with the label it had in the version
/// stored last (`None` for a node made since).
#[derive(Debug, Clone)]
enum Node {
    Element {
        name: String,
        attributes: Vec<Attribute>,
        children: Vec<Node>,
        label: Option<OrdPath>,
    },
    Text {
        text: String,
        label: Option<OrdPath>,
    },
    Comment {
        text: String,
        label: Option<OrdPath>,
    },
}

#[derive(Debug, Clone)]
struct Attribute {
    name: String,
    value: String,
    label: Option<OrdPath>,
}

impl Node {
    fn element(name: &str) -> Self {
        Node::Element {
            name: name.to_owned(),
            attributes: Vec::new(),
            children: Vec::new(),
            label: None,
        }
    }

    fn text(text: &str) -> Self {
        Node::Text {
            text: text.to_owned(),
            label: None,
        }
    }

    fn xml(&self, out: &mut String) {
        match self {
            Node::Element {
                name,
                attributes,
                children,
                ..
            } => {
                out.push('<');
                out.push_str(name);
                for a in attributes {
                    out.push_str(&format!(" {}=\"{}\"", a.name, a.value));
                }
                if children.is_empty() {
                    out.push_str("/>");
                    return;
                }
                out.push('>');
                for c in children {
                    c.xml(out);
                }
                out.push_str(&format!("</{name}>"));
            }
            Node::Text { text, .. } => out.push_str(text),
            Node::Comment { text, .. } => out.push_str(&format!("<!--{text}-->")),
        }
    }

    /// The labels in node order: an element, its attributes, its content.
    fn labels(&self, out: &mut Vec<Option<OrdPath>>) {
        match self {
            Node::Element {
                attributes,
                children,
                label,
                ..
            } => {
                out.push(label.clone());
                out.extend(attributes.iter().map(|a| a.label.clone()));
                for c in children {
                    c.labels(out);
                }
            }
            Node::Text { label, .. } | Node::Comment { label, .. } => out.push(label.clone()),
        }
    }

    /// Takes the labels the stored version gave, in node order, checking
    /// that kept ones stayed, new ones are fresh, and each is a child of
    /// its parent's.
    fn take_labels(
        &mut self,
        parent: &OrdPath,
        stored: &mut impl Iterator<Item = OrdPath>,
        ever: &mut HashSet<OrdPath>,
    ) -> Result<(), String> {
        let mut take = |label: &mut Option<OrdPath>| -> Result<OrdPath, String> {
            let got = stored.next().ok_or("too few stored nodes")?;
            check_child(parent, &got, label, ever)?;
            Ok(got)
        };
        match self {
            Node::Element {
                attributes,
                children,
                label,
                ..
            } => {
                let me = take(label)?;
                for a in attributes {
                    let got = stored.next().ok_or("too few stored nodes")?;
                    check_child(&me, &got, &mut a.label, ever)?;
                }
                for c in children {
                    c.take_labels(&me, stored, ever)?;
                }
            }
            Node::Text { label, .. } | Node::Comment { label, .. } => {
                take(label)?;
            }
        }
        Ok(())
    }
}

fn check_child(
    parent: &OrdPath,
    got: &OrdPath,
    label: &mut Option<OrdPath>,
    ever: &mut HashSet<OrdPath>,
) -> Result<(), String> {
    if !parent.is_parent_of(got) {
        return Err(format!("{got} is not a child of {parent}"));
    }
    match label {
        Some(k) if k != got => Err(format!("kept {k} came back as {got}")),
        Some(_) => Ok(()),
        None if !ever.insert(got.clone()) => Err(format!("{got} was reused")),
        None => {
            *label = Some(got.clone());
            Ok(())
        }
    }
}

/// A small deterministic random source.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// The paths of every element under (and including) `n`.
fn element_paths(n: &Node, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
    if let Node::Element { children, .. } = n {
        out.push(path.clone());
        for (i, c) in children.iter().enumerate() {
            path.push(i);
            element_paths(c, path, out);
            path.pop();
        }
    }
}

fn at<'a>(n: &'a mut Node, path: &[usize]) -> &'a mut Node {
    match path.split_first() {
        None => n,
        Some((&i, rest)) => match n {
            Node::Element { children, .. } => at(&mut children[i], rest),
            _ => unreachable!("paths lead through elements"),
        },
    }
}

const NAMES: [&str; 4] = ["a", "b", "c", "d"];

/// A new subtree: an element with up to two children.
fn subtree(rng: &mut Rng) -> Node {
    let mut e = Node::element(NAMES[rng.below(4)]);
    if let Node::Element { children, .. } = &mut e {
        for _ in 0..rng.below(3) {
            children.push(if rng.below(2) == 0 {
                Node::text("x")
            } else {
                Node::element(NAMES[rng.below(4)])
            });
        }
    }
    e
}

/// One random edit, as XQUF primitives would make it: what a primitive
/// keeps (renamed nodes, nodes whose value is replaced) keeps its label.
fn edit(root: &mut Node, rng: &mut Rng, word: &mut u32) {
    let mut paths = Vec::new();
    element_paths(root, &mut Vec::new(), &mut paths);
    let path = paths[rng.below(paths.len())].clone();
    *word += 1;
    let fresh = format!("w{word}");
    let Node::Element {
        name,
        attributes,
        children,
        ..
    } = at(root, &path)
    else {
        return;
    };
    let len = children.len();
    match rng.below(11) {
        0 => children.insert(rng.below(len + 1), subtree(rng)),
        1 if len > 0 => {
            children.remove(rng.below(len));
        }
        2 => *name = NAMES[rng.below(4)].to_owned(),
        3 if len > 0 => children[rng.below(len)] = subtree(rng),
        4 => {
            let n = format!("t{}", attributes.len() + rng.below(3));
            if attributes.iter().all(|a| a.name != n) {
                let at = rng.below(attributes.len() + 1);
                attributes.insert(
                    at,
                    Attribute {
                        name: n,
                        value: fresh,
                        label: None,
                    },
                );
            }
        }
        5 if !attributes.is_empty() => {
            attributes.remove(rng.below(attributes.len()));
        }
        6 if !attributes.is_empty() => {
            let i = rng.below(attributes.len());
            attributes[i].value = fresh;
        }
        7 => {
            if let Some(Node::Text { text, .. }) =
                children.iter_mut().find(|c| matches!(c, Node::Text { .. }))
            {
                *text = fresh;
            }
        }
        8 => children.insert(rng.below(len + 1), Node::text(&fresh)),
        9 => *children = vec![Node::text(&fresh)],
        10 => children.insert(
            rng.below(len + 1),
            Node::Comment {
                text: fresh,
                label: None,
            },
        ),
        _ => {}
    }
    merge_text(root);
}

/// Adjacent text nodes become one, as they would in the stored document;
/// the first one's label stays.
fn merge_text(n: &mut Node) {
    let Node::Element { children, .. } = n else {
        return;
    };
    let mut out: Vec<Node> = Vec::new();
    for c in children.drain(..) {
        if let (Some(Node::Text { text: a, .. }), Node::Text { text: b, .. }) = (out.last_mut(), &c)
        {
            a.push_str(b);
            continue;
        }
        out.push(c);
    }
    for c in &mut out {
        merge_text(c);
    }
    *children = out;
}

/// The labels of `doc` after the document node, in document order.
fn stored_labels(doc: &StoredDocument) -> Vec<OrdPath> {
    doc.records()
        .iter()
        .filter_map(|r| r.label.clone())
        .skip(1)
        .collect()
}

/// Stores the model as version 1, then `versions` edited versions, each
/// under the document's own ID (`in_place`), or under the next document ID
/// with the one before deleted in the same transaction, checking each as
/// it is read back.
fn run_versions(seed: u64, versions: usize, in_place: bool) -> Result<(), String> {
    let sim = Sim::new(seed);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let mut rng = Rng(seed | 1);
    let mut root = subtree(&mut rng);
    merge_text(&mut root);
    let mut word = 0;
    h.block_on(async move {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let mut xml = String::new();
        root.xml(&mut xml);
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, xml.as_bytes()).await.unwrap();
        txn.commit().await.unwrap();
        let mut ever = HashSet::new();
        let doc = store.read(&db.snapshot(), 1).await.unwrap().unwrap();
        let labels = stored_labels(&doc);
        ever.extend(labels.iter().cloned());
        let mut it = labels.into_iter();
        root.take_labels(&OrdPath::root(), &mut it, &mut HashSet::new())?;
        let mut old = doc;
        for v in 2..=versions as u64 + 1 {
            for _ in 0..1 + rng.below(4) {
                edit(&mut root, &mut rng, &mut word);
            }
            let mut xml = String::new();
            root.xml(&mut xml);
            let evs = events(&xml);
            let mut kept = Vec::new();
            root.labels(&mut kept);
            let txn = db.begin().await.unwrap();
            let (id, before) = if in_place { (1, 1) } else { (v, v - 1) };
            let earlier = db.snapshot();
            store
                .store_version(&txn, &old, id, v, &evs, &kept)
                .await
                .map_err(|e| format!("version {v} of {xml}: {e}"))?;
            if !in_place {
                store.delete(&txn, before).await.unwrap();
            }
            txn.commit().await.unwrap();
            let still = store.read(&earlier, before).await.unwrap().unwrap();
            if still.records() != old.records() {
                return Err(format!("version {v} shows in an earlier snapshot"));
            }
            let snap = db.snapshot();
            if !in_place && store.read(&snap, before).await.unwrap().is_some() {
                return Err(format!("version {} is still there", v - 1));
            }
            let doc = store.read(&snap, id).await.unwrap().unwrap();
            let doc = doc.with_version(v);
            if doc.events() != evs {
                return Err(format!("version {v} of {xml} does not round-trip"));
            }
            let labels = stored_labels(&doc);
            if labels.windows(2).any(|w| w[0] >= w[1]) {
                return Err(format!("version {v}: labels out of document order"));
            }
            let mut it = labels.into_iter();
            root.take_labels(&OrdPath::root(), &mut it, &mut ever)
                .map_err(|e| format!("version {v} of {xml}: {e}"))?;
            if it.next().is_some() {
                return Err(format!("version {v}: too many stored nodes"));
            }
            old = doc;
        }
        Ok(())
    })
    .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn edits_keep_labels_and_never_reuse_them(seed in any::<u64>()) {
        for in_place in [false, true] {
            let r = run_versions(seed, 8, in_place);
            prop_assert!(r.is_ok(), "{}", r.unwrap_err());
        }
    }
}

#[test]
fn bad_kept_labels_are_refused() {
    let sim = Sim::new(5);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        store
            .store_xml(&txn, 1, b"<r a=\"1\"><x/><y/></r>")
            .await
            .unwrap();
        let old = store.read(txn.snapshot(), 1).await.unwrap().unwrap();
        let l = |o: &[i64]| Some(OrdPath::from_ordinals(o));
        let evs = events("<r a=\"1\"><x/><y/></r>");
        // r, @a, x, y as stored: 1, 1.1, 1.3, 1.5.
        let good = [l(&[1]), l(&[1, 1]), l(&[1, 3]), l(&[1, 5])];
        let bad = |kept: &[Option<OrdPath>]| {
            let store = &store;
            let (txn, old, evs) = (&txn, &old, &evs);
            let kept = kept.to_vec();
            async move {
                matches!(
                    store.store_version(txn, old, 2, 2, evs, &kept).await,
                    Err(NodeStoreError::BadEvents(_))
                )
            }
        };
        // Swapped siblings, a label that was never there, a kept node in
        // a new one, a node of another kind, too few labels.
        assert!(bad(&[l(&[1]), l(&[1, 1]), l(&[1, 5]), l(&[1, 3])]).await);
        assert!(bad(&[l(&[1]), l(&[1, 1]), l(&[1, 3]), l(&[1, 7])]).await);
        assert!(bad(&[None, l(&[1, 1]), None, None]).await);
        assert!(bad(&[l(&[1]), l(&[1, 3]), l(&[1, 1]), l(&[1, 5])]).await);
        assert!(bad(&good[..3]).await);
        // An older stamp, and the right labels.
        assert!(matches!(
            store.store_version(&txn, &old, 2, 1, &evs, &good).await,
            Err(NodeStoreError::BadEvents(_))
        ));
        store
            .store_version(&txn, &old, 2, 2, &evs, &good)
            .await
            .unwrap();
        // An element inserted between x and y takes a careted label
        // stamped with the version.
        let evs = events("<r a=\"1\"><x/><n/><y/></r>");
        let kept = [l(&[1]), l(&[1, 1]), l(&[1, 3]), None, l(&[1, 5])];
        let new = store.read(txn.snapshot(), 2).await.unwrap().unwrap();
        let (_, doc, _) = store
            .store_version(&txn, &new, 3, 3, &evs, &kept)
            .await
            .unwrap();
        let labels: Vec<String> = stored_labels(&doc)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(labels, ["1", "1.1", "1.3", "1.4.7", "1.5"]);
    })
    .unwrap();
}

/// The version 1 document of the crash test, and version 2: a comment and
/// an element inserted, and every `c` that `renamed` picks renamed, over
/// several chunks.
fn crash_versions(renamed: fn(u32) -> bool) -> (String, String) {
    let mut v1 = String::from("<r>");
    let mut v2 = String::from("<r><!--new-->");
    for i in 0..3000 {
        v1.push_str(&format!("<c n=\"{i}\">text {i}</c>"));
        let name = if renamed(i) { "d" } else { "c" };
        v2.push_str(&format!("<{name} n=\"{i}\">text {i}</{name}>"));
        if i == 1500 {
            v2.push_str("<inserted/>");
        }
    }
    v1.push_str("</r>");
    v2.push_str("</r>");
    (v1, v2)
}

/// The kept labels of version 2: everything but the comment and the
/// inserted element.
fn crash_kept(old: &StoredDocument) -> Vec<Option<OrdPath>> {
    let mut labels = stored_labels(old).into_iter().map(Some);
    let mut kept = vec![labels.next().unwrap(), None];
    for i in 0..3000 {
        // c, @n, text.
        kept.extend(labels.by_ref().take(3));
        if i == 1500 {
            kept.push(None);
        }
    }
    kept
}

#[test]
fn a_crash_while_a_version_is_written_leaves_one_version() {
    crash_while_a_version_is_written("nodestore-version-crash", 2, |_| true);
}

#[test]
fn a_crash_while_a_version_is_written_in_place_leaves_one_version() {
    crash_while_a_version_is_written("nodestore-version-in-place-crash", 1, |_| true);
}

/// Only a few chunks change, so only those are written (decision
/// `partial-writes`).
#[test]
fn a_crash_while_parts_of_a_version_are_written_leaves_one_version() {
    crash_while_a_version_is_written("nodestore-version-parts-crash", 1, |i| i > 2990);
}

/// Writes version 2 of document 1 as document `id`, and crashes at a
/// random moment.
fn crash_while_a_version_is_written(name: &str, id: u64, renamed: fn(u32) -> bool) {
    let (v1, v2) = crash_versions(renamed);
    let (e1, e2) = (events(&v1), events(&v2));
    Runner::new(name).faults(FaultConfig::default()).run(|sim| {
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            store.store_xml(&txn, 1, v1.as_bytes()).await.unwrap();
            txn.commit().await.unwrap();
        })
        .map_err(|e| e.to_string())?;
        sim.crash();
        // Version 2 replaces version 1 in one transaction.
        let (fs2, e2c) = (fs.clone(), e2.clone());
        let task = h.spawn(async move {
            let db = Database::open(&fs2, Path::new(DIR), config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let old = store.read(&db.snapshot(), 1).await.unwrap().unwrap();
            let kept = crash_kept(&old);
            let txn = db.begin().await.unwrap();
            store
                .store_version(&txn, &old, id, 2, &e2c, &kept)
                .await
                .unwrap();
            if id != 1 {
                store.delete(&txn, 1).await.unwrap();
            }
            txn.commit().await.unwrap();
        });
        // About half the crashes land before the commit.
        let wait = h.random_below(15_000_000);
        h.block_on(h.sleep(Duration::from_nanos(wait)))
            .map_err(|e| e.to_string())?;
        drop(task);
        sim.crash();
        h.block_on(async {
            let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let snap = db.snapshot();
            let one = store.read(&snap, 1).await.unwrap();
            let two = store.read(&snap, 2).await.unwrap();
            match (one, two) {
                (Some(d), None) if id == 1 && d.events() == e2 => Ok(()),
                (Some(d), None) if d.events() == e1 => Ok(()),
                (None, Some(d)) if d.events() == e2 => Ok(()),
                (one, two) => Err(format!(
                    "after the crash: version 1 {}, version 2 {}",
                    if one.is_some() { "there" } else { "gone" },
                    if two.is_some() { "there" } else { "gone" },
                )),
            }
        })
        .map_err(|e| e.to_string())?
    });
}

/// A new version made from a tree, as an update query makes it, has no
/// entity references, CDATA sections or markup outside the document
/// element. Where the nodes did not change, the old markup comes back.
#[test]
fn markup_of_unchanged_nodes_stays() {
    let old_xml = "<?xml version=\"1.0\"?>\n<!DOCTYPE r [<!ENTITY e \"\u{e9}\">]>\n\
        <r a=\"x&amp;y\"><t>caf&e;</t><c><![CDATA[<b>]]></c><z></z><u>old</u></r>\n<!--end-->\n";
    let want_xml = "<?xml version=\"1.0\"?>\n<!DOCTYPE r [<!ENTITY e \"\u{e9}\">]>\n\
        <r a=\"x&amp;y\"><t>caf&e;</t><c><![CDATA[<b>]]></c><z></z><u>new</u><n/></r>\n<!--end-->\n";
    // What a tree gives: plain text, no written forms, `empty` wherever
    // an element has no content, nothing outside the document element.
    let tree_events = vec![
        start("r", &[("a", "x&y")], false),
        start("t", &[], false),
        Event::Text("caf\u{e9}".into()),
        Event::EndElement(qname("t")),
        start("c", &[], false),
        Event::Text("<b>".into()),
        Event::EndElement(qname("c")),
        start("z", &[], true),
        Event::EndElement(qname("z")),
        start("u", &[], false),
        Event::Text("new".into()),
        Event::EndElement(qname("u")),
        start("n", &[], true),
        Event::EndElement(qname("n")),
        Event::EndElement(qname("r")),
        Event::Comment("end".into()),
    ];
    let sim = Sim::new(9);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, old_xml.as_bytes()).await.unwrap();
        let old = store.read(txn.snapshot(), 1).await.unwrap().unwrap();
        // r, @a, t, its text, c, its text, z, u, its text, comment.
        let labels = stored_labels(&old);
        assert_eq!(labels.len(), 10);
        let l = |i: usize| Some(labels[i].clone());
        let kept = [
            l(0),
            l(1),
            l(2),
            l(3),
            l(4),
            l(5),
            l(6),
            l(7),
            l(8),
            None,
            l(9),
        ];
        let (_, doc, _) = store
            .store_version(&txn, &old, 2, 2, &tree_events, &kept)
            .await
            .unwrap();
        assert_eq!(doc.events(), events(want_xml));
    })
    .unwrap();
}

fn qname(local: &str) -> urdr_xml_parse::QName {
    urdr_xml_parse::QName {
        prefix: None,
        local: local.into(),
        uri: None,
    }
}

fn start(name: &str, attributes: &[(&str, &str)], empty: bool) -> Event {
    Event::StartElement(urdr_xml_parse::StartElement {
        name: qname(name),
        attributes: attributes
            .iter()
            .map(|(n, v)| urdr_xml_parse::Attribute {
                name: qname(n),
                value: (*v).into(),
                raw: None,
                specified: true,
                declared: urdr_xml_parse::AttributeType::Cdata,
            })
            .collect(),
        namespaces: Vec::new(),
        empty,
    })
}
