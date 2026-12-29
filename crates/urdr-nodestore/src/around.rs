//! Reading only what an edit of some nodes needs (work package U-10,
//! decision `edit-reads`).
//!
//! An update query that finds its nodes through an index changes little
//! of a document, and the new version is made from the parts around those
//! nodes: each node with its subtree, the elements above it with their
//! attributes, and its neighbours. The neighbours are there because an
//! edit beside a node looks at them: a new node's label lies between
//! theirs, and two texts that come to stand side by side become one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use urdr_io::Fs;
use urdr_txn::Snapshot;

use crate::doc::StoredDocument;
use crate::error::{NodeStoreError, Result};
use crate::names::Name;
use crate::ordpath::OrdPath;
use crate::record::{Body, Record};
use crate::store::{DirEntry, NodeStore, chunk_of};

/// Why a read in part gave nothing.
enum Stop {
    Failed(NodeStoreError),
    /// The document is better read whole.
    Whole,
}

impl From<NodeStoreError> for Stop {
    fn from(e: NodeStoreError) -> Self {
        Self::Failed(e)
    }
}

type Step<T> = std::result::Result<T, Stop>;

/// Where a record is: the place of its chunk in the directory, and its
/// own among the chunk's records with a label.
type Place = (usize, usize);

/// The chunks read so far of a document, for finding nodes by label and
/// going to the ones next to them.
struct Chunks<'a, F: Fs + Clone> {
    store: &'a NodeStore<F>,
    snapshot: &'a Snapshot,
    doc: u64,
    dir: Vec<DirEntry>,
    read: BTreeMap<usize, Vec<Record>>,
    /// How many chunks to read at most.
    most: usize,
}

impl<F: Fs + Clone> Chunks<'_, F> {
    async fn load(&mut self, i: usize) -> Step<()> {
        if self.read.contains_key(&i) {
            return Ok(());
        }
        if self.read.len() >= self.most {
            return Err(Stop::Whole);
        }
        let chunk = self
            .store
            .fetch_chunk(self.snapshot, self.doc, &self.dir[i])
            .await?;
        let mut records = Vec::new();
        chunk.decode_into(self.doc, &mut records)?;
        // Markers belong to the nodes after them, and stay as they are
        // stored unless those change; a changed node loses them, as it
        // does when the document is read whole.
        records.retain(|r| r.label.is_some());
        self.read.insert(i, records);
        Ok(())
    }

    fn at(&self, (i, n): Place) -> Option<(&OrdPath, &Record)> {
        let r = self.read.get(&i)?.get(n)?;
        Some((r.label.as_ref()?, r))
    }

    /// The place of node `label`. An index named it, or it is above one
    /// that is there: a document without it is read whole, to say what is
    /// wrong as before.
    async fn find(&mut self, label: &OrdPath) -> Step<Place> {
        let i = chunk_of(&self.dir, label.as_bytes());
        self.load(i).await?;
        self.read
            .get(&i)
            .and_then(|c| {
                c.binary_search_by(|r| r.label.as_ref().cmp(&Some(label)))
                    .ok()
            })
            .map(|n| (i, n))
            .ok_or(Stop::Whole)
    }

    /// The place after `place`, `None` at the document's end.
    async fn after(&mut self, (mut i, n): Place) -> Step<Option<Place>> {
        let mut n = n + 1;
        while self.at((i, n)).is_none() {
            (i, n) = (i + 1, 0);
            if i >= self.dir.len() {
                return Ok(None);
            }
            self.load(i).await?;
        }
        Ok(Some((i, n)))
    }

    /// The place before `place`, `None` at the document's start.
    async fn before(&mut self, (mut i, mut n): Place) -> Step<Option<Place>> {
        while n == 0 {
            let Some(at) = i.checked_sub(1) else {
                return Ok(None);
            };
            i = at;
            self.load(i).await?;
            n = self.read.get(&i).map_or(0, Vec::len);
        }
        Ok(Some((i, n - 1)))
    }
}

/// Whether `r` is an element, whose content the neighbour search does not
/// look past.
fn is_element(r: &Record) -> bool {
    matches!(r.body, Body::Element { .. })
}

/// The records an edit of `targets` needs, by label, and the targets it
/// has whole: those that are in no other, with the element of an
/// attribute in its place.
async fn gather<F: Fs + Clone>(
    chunks: &mut Chunks<'_, F>,
    targets: &[OrdPath],
) -> Step<(BTreeMap<OrdPath, Record>, Vec<OrdPath>)> {
    let mut wanted: Vec<OrdPath> = Vec::with_capacity(targets.len());
    for t in targets {
        let at = chunks.find(t).await?;
        let attribute = chunks
            .at(at)
            .is_some_and(|(_, r)| matches!(r.body, Body::Attribute { .. }));
        wanted.push(if attribute {
            t.parent().ok_or(Stop::Whole)?
        } else {
            t.clone()
        });
    }
    wanted.sort_unstable();
    let mut tops: Vec<OrdPath> = Vec::with_capacity(wanted.len());
    for t in wanted {
        // The document element is the whole document.
        if t.depth() <= 1 {
            return Err(Stop::Whole);
        }
        if tops
            .last()
            .is_none_or(|top| !t.as_bytes().starts_with(top.as_bytes()))
        {
            tops.push(t);
        }
    }
    let mut kept: BTreeMap<OrdPath, Record> = BTreeMap::new();
    let mut above: HashSet<OrdPath> = HashSet::new();
    for top in &tops {
        let parent = top.parent().ok_or(Stop::Whole)?;
        let first = chunks.find(top).await?;
        // The subtree, then the nodes after it up to the next element.
        let mut at = Some(first);
        while let Some(place) = at {
            let Some((label, r)) = chunks.at(place) else {
                break;
            };
            let inside = label.as_bytes().starts_with(top.as_bytes());
            if !inside && label.parent().as_ref() != Some(&parent) {
                break;
            }
            let last = !inside && is_element(r);
            kept.insert(label.clone(), r.clone());
            if last {
                break;
            }
            at = chunks.after(place).await?;
        }
        // The nodes before it, back to an element: of one with content,
        // only its own record.
        let mut at = chunks.before(first).await?;
        while let Some(place) = at {
            let Some((label, r)) = chunks.at(place) else {
                break;
            };
            let of_parent = label.parent().as_ref() == Some(&parent);
            if *label == parent || (of_parent && matches!(r.body, Body::Attribute { .. })) {
                break;
            }
            let mut sibling = label.clone();
            while let Some(p) = sibling.parent().filter(|p| *p != parent) {
                sibling = p;
            }
            let place = if sibling == *label {
                place
            } else {
                chunks.find(&sibling).await?
            };
            let Some((label, r)) = chunks.at(place) else {
                break;
            };
            let last = is_element(r);
            kept.insert(label.clone(), r.clone());
            if last {
                break;
            }
            at = chunks.before(place).await?;
        }
        // The elements above, with their attributes.
        let mut up = Some(parent);
        while let Some(label) = up {
            if !above.insert(label.clone()) {
                break;
            }
            let mut at = Some(chunks.find(&label).await?);
            while let Some(place) = at {
                let Some((l, r)) = chunks.at(place) else {
                    break;
                };
                let own = *l == label
                    || (matches!(r.body, Body::Attribute { .. })
                        && l.parent().as_ref() == Some(&label));
                if !own {
                    break;
                }
                kept.insert(l.clone(), r.clone());
                at = chunks.after(place).await?;
            }
            up = label.parent();
        }
    }
    Ok((kept, tops))
}

impl<F: Fs + Clone> NodeStore<F> {
    /// Reads the parts of document `doc` that an edit of the nodes
    /// `targets` needs: each target's subtree (an attribute's element
    /// instead of the attribute), the elements above it with their
    /// attributes, and its neighbours: the nodes before and after it, up
    /// to and with the next element, of which only the element itself.
    ///
    /// The result is [partial](StoredDocument::is_partial), and says what
    /// it has whole ([`StoredDocument::whole_parts`]). A new version made
    /// from it can be stored ([`NodeStore::prepare_version`]) when the
    /// edit changes nothing but what is in those parts and what is next
    /// to them.
    ///
    /// `None` when the document is better read whole: a target is its
    /// document element or is not there, or more than a quarter of the
    /// document's chunks would be read. Also `None` for a document that
    /// is not stored.
    ///
    /// # Errors
    /// Storage errors, or a damaged chunk.
    pub async fn read_around(
        &self,
        snapshot: &Snapshot,
        doc: u64,
        targets: &[OrdPath],
    ) -> Result<Option<StoredDocument>> {
        let dir = self.directory(snapshot, doc).await?;
        let most = dir.len() / 4;
        if targets.is_empty() || most == 0 {
            return Ok(None);
        }
        let mut chunks = Chunks {
            store: self,
            snapshot,
            doc,
            dir,
            read: BTreeMap::new(),
            most,
        };
        let (kept, tops) = match gather(&mut chunks, targets).await {
            Ok(found) => found,
            Err(Stop::Whole) => return Ok(None),
            Err(Stop::Failed(e)) => return Err(e),
        };
        let records: Vec<Record> = kept.into_values().collect();
        let mut names: HashMap<u32, Arc<Name>> = HashMap::new();
        for r in &records {
            if let Body::Element { name, .. } | Body::Attribute { name, .. } = &r.body
                && !names.contains_key(name)
            {
                names.insert(*name, self.name(*name).await?);
            }
        }
        StoredDocument::new(doc, records, names).map(|d| Some(d.with_whole_parts(tops)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use urdr_bufmgr::BufferConfig;
    use urdr_sim::{Sim, SimFs, SimHandle};
    use urdr_txn::{Database, DbConfig};
    use urdr_wal::WalConfig;
    use urdr_xdm::{NodeKey, NodeKind, TreeSource};

    use super::*;
    use crate::edit::Changes;

    async fn create(fs: &SimFs) -> Database<SimFs> {
        let config = DbConfig {
            buffer: BufferConfig {
                capacity: 256,
                max_pages: 1 << 16,
            },
            wal: WalConfig {
                segment_size: 4 * 1024 * 1024,
            },
        };
        Database::create(fs, Path::new("/db"), *b"nodestore-around", config)
            .await
            .unwrap()
    }

    /// Content of random shape: elements in elements, with attributes,
    /// text, comments and nothing at all between them.
    fn content(h: &SimHandle, depth: u64, out: &mut String) {
        for _ in 0..h.random_below(if depth < 3 { 14 } else { 4 }) {
            match h.random_below(9) {
                0 | 1 => out.push_str(&"word ".repeat(1 + h.random_below(12) as usize)),
                2 => out.push_str("<!--note-->"),
                3 => out.push_str("<e a='1' b='2'/>"),
                4 => out.push_str("<![CDATA[]]>"),
                _ => {
                    out.push_str("<e");
                    if h.random_chance(0.3) {
                        out.push_str(&format!(
                            " a='{}'",
                            "x".repeat(h.random_below(900) as usize)
                        ));
                    }
                    out.push('>');
                    if depth < 7 {
                        content(h, depth + 1, out);
                    }
                    out.push_str("</e>");
                }
            }
        }
    }

    fn label(doc: &StoredDocument, k: NodeKey) -> OrdPath {
        doc.label(k).unwrap().clone()
    }

    fn add_with_attributes(doc: &StoredDocument, k: NodeKey, to: &mut BTreeSet<OrdPath>) {
        to.insert(label(doc, k));
        let mut a = doc.first_attribute(k);
        while let Some(x) = a {
            to.insert(label(doc, x));
            a = doc.next_attribute(x);
        }
    }

    fn add_subtree(doc: &StoredDocument, k: NodeKey, to: &mut BTreeSet<OrdPath>) {
        add_with_attributes(doc, k, to);
        let mut c = doc.first_child(k);
        while let Some(x) = c {
            add_subtree(doc, x, to);
            c = doc.next_sibling(x);
        }
    }

    /// What reading around `targets` has to give, found by walking the
    /// whole document.
    fn expected(doc: &StoredDocument, targets: &[NodeKey]) -> BTreeSet<OrdPath> {
        let mut out = BTreeSet::new();
        for &t in targets {
            let t = if doc.kind(t) == NodeKind::Attribute {
                doc.parent(t).unwrap()
            } else {
                t
            };
            add_subtree(doc, t, &mut out);
            let parent = doc.parent(t).unwrap();
            let mut siblings = Vec::new();
            let mut c = doc.first_child(parent);
            while let Some(x) = c {
                siblings.push(x);
                c = doc.next_sibling(x);
            }
            let at = siblings.iter().position(|s| *s == t).unwrap();
            let mut near = |s: &NodeKey| {
                out.insert(label(doc, *s));
                doc.kind(*s) == NodeKind::Element
            };
            let _ = siblings[..at].iter().rev().any(&mut near);
            let _ = siblings[at + 1..].iter().any(&mut near);
            let mut up = Some(parent);
            while let Some(a) = up {
                add_with_attributes(doc, a, &mut out);
                up = doc.parent(a);
            }
        }
        out
    }

    async fn random_reads(h: SimHandle, fs: SimFs) -> usize {
        let db = create(&fs).await;
        let store = NodeStore::open(&db).await.unwrap();
        let mut xml = String::from("<!--first--><r z='1'>");
        for _ in 0..12 {
            content(&h, 0, &mut xml);
        }
        xml.push_str("</r><!--last-->");
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, xml.as_bytes()).await.unwrap();
        txn.commit().await.unwrap();
        let snapshot = db.snapshot();
        let whole = store.read(&snapshot, 1).await.unwrap().unwrap();
        let chunks = store.directory(&snapshot, 1).await.unwrap().len();
        let nodes = whole.node_count() as u64;
        let mut read = 0;
        for _ in 0..150 {
            let targets: Vec<NodeKey> = (0..1 + h.random_below(3))
                .map(|_| NodeKey(h.random_below(nodes)))
                .collect();
            let labels: Vec<OrdPath> = targets.iter().map(|t| label(&whole, *t)).collect();
            let got = store.read_around(&snapshot, 1, &labels).await.unwrap();
            let Some(got) = got else { continue };
            read += 1;
            assert!(chunks >= 4);
            assert!(got.is_partial() && !got.whole_parts().is_empty());
            let want = expected(&whole, &targets);
            let have: BTreeSet<OrdPath> = got
                .records()
                .iter()
                .map(|r| r.label.clone().unwrap())
                .collect();
            assert_eq!(have, want, "around {labels:?}");
            for r in got.records() {
                assert_eq!(Some(r), whole.record(r.label.as_ref().unwrap()));
            }
            // The names are there.
            for k in 0..got.node_count() as u64 {
                let there = whole.find(&label(&got, NodeKey(k))).unwrap();
                assert_eq!(got.name(NodeKey(k)), whole.name(there));
            }
        }
        // The document element, and a node that is not there.
        let root = label(&whole, NodeKey(2));
        assert_eq!(root.depth(), 1);
        for target in [root.clone(), root.child(1_000_001)] {
            let got = store.read_around(&snapshot, 1, &[target]).await.unwrap();
            assert!(got.is_none());
        }
        assert!(
            store
                .read_around(&snapshot, 1, &[])
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .read_around(&snapshot, 9, &[root])
                .await
                .unwrap()
                .is_none()
        );
        read
    }

    #[test]
    fn an_edits_surroundings_are_what_a_walk_finds() {
        let mut read = 0;
        for seed in 1..=12 {
            let sim = Sim::new(seed);
            let (h, fs) = (sim.handle(), sim.fs());
            read += sim.handle().block_on(random_reads(h, fs)).unwrap();
        }
        assert!(read > 500, "{read} reads in part");
    }

    /// An edit never replaces a node that is there and that it did not
    /// read: such an edit is refused, and the document stays.
    #[test]
    fn an_edit_that_would_replace_an_unread_node_is_refused() {
        let sim = Sim::new(5);
        let fs = sim.fs();
        sim.handle()
            .block_on(async {
                let db = create(&fs).await;
                let store = NodeStore::open(&db).await.unwrap();
                let xml = format!("<r>{}</r>", "<e><k>some words here</k></e>".repeat(1_500));
                let txn = db.begin().await.unwrap();
                store.store_xml(&txn, 1, xml.as_bytes()).await.unwrap();
                txn.commit().await.unwrap();
                let whole = store.read(&db.snapshot(), 1).await.unwrap().unwrap();
                let root = label(&whole, NodeKey(1));
                let old = store
                    .read_around(&db.snapshot(), 1, &[root.child(1_001)])
                    .await
                    .unwrap()
                    .unwrap();
                let far = whole.record(&root.child(1_009)).unwrap().clone();
                assert!(old.find(&root.child(1_009)).is_none());
                let mut changes = Changes::default();
                changes.nodes.insert(root.child(1_009), Some(vec![far]));
                let txn = db.begin().await.unwrap();
                let refused = store.write_changes(&txn, 1, &changes, Some(&old)).await;
                assert!(
                    matches!(refused, Err(NodeStoreError::Corrupt(_))),
                    "{refused:?}"
                );
                txn.abort().await.unwrap();
                let now = store.read(&db.snapshot(), 1).await.unwrap().unwrap();
                assert_eq!(now.records(), whole.records());
            })
            .unwrap();
    }
}
