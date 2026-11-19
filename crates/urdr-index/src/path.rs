//! The path summary and the path index.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

use urdr_bufmgr::btree::BTree;
use urdr_io::Fs;
use urdr_nodestore::record::Body;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::{Database, Snapshot, Txn, TxnError, VTree, prefix_end};

/// What went wrong in an index.
#[derive(Debug)]
pub enum IndexError {
    /// The transaction layer or storage failed.
    Txn(TxnError),
    /// Stored index data does not have the expected shape.
    Corrupt(String),
    /// An index definition or a lookup bound is not valid.
    Definition(String),
    /// A key expression failed on a node, so the document cannot be
    /// indexed.
    Evaluation(String),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Txn(e) => write!(f, "{e}"),
            Self::Corrupt(w) => write!(f, "corrupt index: {w}"),
            Self::Definition(w) => write!(f, "invalid index definition: {w}"),
            Self::Evaluation(w) => write!(f, "index key failed: {w}"),
        }
    }
}

impl std::error::Error for IndexError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Txn(e) => Some(e),
            Self::Corrupt(_) | Self::Definition(_) | Self::Evaluation(_) => None,
        }
    }
}

impl From<TxnError> for IndexError {
    fn from(e: TxnError) -> Self {
        Self::Txn(e)
    }
}

impl From<urdr_storage_api::StorageError> for IndexError {
    fn from(e: urdr_storage_api::StorageError) -> Self {
        Self::Txn(TxnError::Storage(e))
    }
}

/// Results of the index layer.
pub type Result<T> = std::result::Result<T, IndexError>;

pub(crate) fn corrupt(w: impl Into<String>) -> IndexError {
    IndexError::Corrupt(w.into())
}

/// A path ID. 0 is the document node; it has no entries.
pub type PathId = u32;

/// Whether a step reaches an element or an attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NodeTest {
    /// An element.
    Element,
    /// An attribute.
    Attribute,
}

/// One step of a stored path: kind, namespace URI (empty for none) and
/// local name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathStep {
    /// Element or attribute.
    pub kind: NodeTest,
    /// Namespace URI; empty for no namespace.
    pub uri: String,
    /// Local name.
    pub local: String,
}

/// A name test of a query step: `None` parts are wildcards.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameTest {
    /// Namespace URI to match (empty string for no namespace).
    pub uri: Option<String>,
    /// Local name to match.
    pub local: Option<String>,
}

impl NameTest {
    /// Matches `local` in no namespace.
    pub fn local(local: &str) -> Self {
        Self {
            uri: Some(String::new()),
            local: Some(local.to_owned()),
        }
    }

    fn matches(&self, s: &PathStep) -> bool {
        self.uri.as_ref().is_none_or(|u| *u == s.uri)
            && self.local.as_ref().is_none_or(|l| *l == s.local)
    }
}

/// How a query step relates to the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepAxis {
    /// `/` (the child axis; the attribute axis for attribute steps).
    Child,
    /// `//` (descendant-or-self, then child or attribute).
    Descendant,
}

/// One step of a path query, from the document node down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// `/` or `//`.
    pub axis: StepAxis,
    /// Element or attribute.
    pub kind: NodeTest,
    /// The name test.
    pub name: NameTest,
}

/// One indexed node: its document and label. Postings sort in document
/// order within a document.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Posting {
    /// The document ID in the node store.
    pub doc: u64,
    /// The node's label.
    pub label: OrdPath,
}

const BY_STEP: u8 = b'p';
const BY_ID: u8 = b'i';

fn kind_byte(k: NodeTest) -> u8 {
    match k {
        NodeTest::Element => 1,
        NodeTest::Attribute => 2,
    }
}

fn encode_step(parent: PathId, s: &PathStep) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + s.uri.len() + s.local.len());
    v.extend_from_slice(&parent.to_be_bytes());
    v.push(kind_byte(s.kind));
    v.extend_from_slice(&(s.uri.len() as u16).to_be_bytes());
    v.extend_from_slice(s.uri.as_bytes());
    v.extend_from_slice(s.local.as_bytes());
    v
}

fn decode_step(b: &[u8]) -> Result<(PathId, PathStep)> {
    if b.len() < 7 {
        return Err(corrupt("short path summary entry"));
    }
    let parent = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let kind = match b[4] {
        1 => NodeTest::Element,
        2 => NodeTest::Attribute,
        k => return Err(corrupt(format!("unknown path step kind {k}"))),
    };
    let ulen = usize::from(u16::from_be_bytes([b[5], b[6]]));
    let uri = b
        .get(7..7 + ulen)
        .ok_or_else(|| corrupt("short path step"))?;
    let local = &b[7 + ulen..];
    let s = |x: &[u8]| String::from_utf8(x.to_vec()).map_err(|_| corrupt("name is not UTF-8"));
    Ok((
        parent,
        PathStep {
            kind,
            uri: s(uri)?,
            local: s(local)?,
        },
    ))
}

/// The path summary and path index of one database.
pub struct PathIndex<F: Fs + Clone> {
    db: Database<F>,
    summary: BTree,
    postings: VTree,
    /// (parent, step) -> path ID.
    ids: RefCell<HashMap<(PathId, PathStep), PathId>>,
    /// path ID -> (parent, step).
    paths: RefCell<HashMap<PathId, (PathId, PathStep)>>,
    next: Cell<PathId>,
    pending: RefCell<HashSet<PathId>>,
}

impl<F: Fs + Clone> fmt::Debug for PathIndex<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathIndex")
            .field("paths", &self.paths.borrow().len())
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> PathIndex<F> {
    /// The path index of `db`, creating its trees on first use. The whole
    /// summary is loaded into memory: it holds one entry per distinct path,
    /// which is small for real collections.
    pub async fn open(db: &Database<F>) -> Result<Self> {
        let summary = db.named_tree("idx.paths").await?;
        let mut raw = Vec::new();
        summary
            .scan(db.trees(), &[BY_ID], |k, v| {
                if k.first() != Some(&BY_ID) {
                    return false;
                }
                raw.push((k.to_vec(), v.to_vec()));
                true
            })
            .await?;
        let mut ids = HashMap::new();
        let mut paths = HashMap::new();
        let mut next = 1;
        for (k, v) in raw {
            if k.len() != 5 {
                return Err(corrupt("path ID key is not 5 bytes"));
            }
            let id = u32::from_be_bytes([k[1], k[2], k[3], k[4]]);
            let (parent, step) = decode_step(&v)?;
            ids.insert((parent, step.clone()), id);
            paths.insert(id, (parent, step));
            next = next.max(id.saturating_add(1));
        }
        Ok(Self {
            db: db.clone(),
            summary,
            postings: VTree::named(db, "idx.path").await?,
            ids: RefCell::new(ids),
            paths: RefCell::new(paths),
            next: Cell::new(next),
            pending: RefCell::default(),
        })
    }

    /// The ID of the path `parent` + `step`, adding it to the summary if
    /// new. Like the name dictionary, the summary is not versioned: a path
    /// added by a transaction that aborts stays, with no entries.
    async fn intern(&self, parent: PathId, step: &PathStep) -> Result<PathId> {
        let key = (parent, step.clone());
        loop {
            let found = self.ids.borrow().get(&key).copied();
            if let Some(id) = found {
                if self.pending.borrow().contains(&id) {
                    urdr_txn::yield_now().await;
                    continue;
                }
                return Ok(id);
            }
            let id = self.next.get();
            if id == PathId::MAX {
                return Err(corrupt("path summary is full"));
            }
            self.next.set(id + 1);
            self.ids.borrow_mut().insert(key.clone(), id);
            self.paths.borrow_mut().insert(id, key.clone());
            self.pending.borrow_mut().insert(id);
            let enc = encode_step(parent, step);
            let mut by_id = vec![BY_ID];
            by_id.extend_from_slice(&id.to_be_bytes());
            let mut by_step = vec![BY_STEP];
            by_step.extend_from_slice(&enc);
            let trees = self.db.trees();
            let r = match self.summary.put(trees, &by_id, &enc).await {
                Ok(()) => self.summary.put(trees, &by_step, &id.to_be_bytes()).await,
                Err(e) => Err(e),
            };
            self.pending.borrow_mut().remove(&id);
            if let Err(e) = r {
                self.ids.borrow_mut().remove(&key);
                self.paths.borrow_mut().remove(&id);
                return Err(e.into());
            }
            return Ok(id);
        }
    }

    /// The path of every element and attribute of `doc`, in document order.
    pub(crate) async fn postings_of(&self, doc: &StoredDocument) -> Result<Vec<(PathId, OrdPath)>> {
        let mut out = Vec::new();
        // Open elements: (label, path ID). The document node is path 0.
        let mut stack: Vec<(OrdPath, PathId)> = Vec::new();
        for r in doc.records() {
            let Some(label) = &r.label else { continue };
            let (kind, name) = match &r.body {
                Body::Document => {
                    stack.clear();
                    stack.push((label.clone(), 0));
                    continue;
                }
                Body::Element { name, .. } => (NodeTest::Element, *name),
                Body::Attribute { name, .. } => (NodeTest::Attribute, *name),
                _ => continue,
            };
            while stack.len() > 1 && !stack.last().is_some_and(|(l, _)| l.is_parent_of(label)) {
                stack.pop();
            }
            let parent = stack
                .last()
                .filter(|(l, _)| l.is_parent_of(label))
                .map(|&(_, p)| p)
                .ok_or_else(|| corrupt(format!("node {label} has no parent element")))?;
            let n = doc
                .name_by_id(name)
                .ok_or_else(|| corrupt(format!("name {name} is missing from the document")))?;
            let step = PathStep {
                kind,
                uri: n.uri.clone().unwrap_or_default(),
                local: n.local.clone(),
            };
            let id = self.intern(parent, &step).await?;
            out.push((id, label.clone()));
            if kind == NodeTest::Element {
                stack.push((label.clone(), id));
            }
        }
        Ok(out)
    }

    fn key(path: PathId, doc: u64, label: &OrdPath) -> Vec<u8> {
        let mut k = Vec::with_capacity(12 + label.as_bytes().len());
        k.extend_from_slice(&path.to_be_bytes());
        k.extend_from_slice(&doc.to_be_bytes());
        k.extend_from_slice(label.as_bytes());
        k
    }

    /// Indexes every element and attribute of `doc` in `txn`.
    pub async fn add(&self, txn: &Txn<F>, doc: &StoredDocument) -> Result<()> {
        let mut entries = self.postings_of(doc).await?;
        // Key order: writes land in order, leaf after leaf.
        entries.sort();
        for (path, label) in entries {
            self.postings
                .put(txn, &Self::key(path, doc.doc_id(), &label), &[])
                .await?;
        }
        Ok(())
    }

    /// Removes the entries of `doc` in `txn`.
    pub async fn remove(&self, txn: &Txn<F>, doc: &StoredDocument) -> Result<()> {
        let mut entries = self.postings_of(doc).await?;
        entries.sort();
        for (path, label) in entries {
            self.postings
                .delete(txn, &Self::key(path, doc.doc_id(), &label))
                .await?;
        }
        Ok(())
    }

    /// The path with ID `id`, from the document node down.
    pub fn path(&self, id: PathId) -> Option<Vec<PathStep>> {
        let paths = self.paths.borrow();
        let mut out = Vec::new();
        let mut at = id;
        while at != 0 {
            let (parent, step) = paths.get(&at)?;
            out.push(step.clone());
            at = *parent;
        }
        out.reverse();
        Some(out)
    }

    /// Every path ID in the summary.
    pub fn path_ids(&self) -> Vec<PathId> {
        let mut v: Vec<PathId> = self.paths.borrow().keys().copied().collect();
        v.sort_unstable();
        v
    }

    /// The path IDs whose paths match `steps`, a path expression of child
    /// (`/`) and descendant (`//`) steps from the document node.
    pub fn match_paths(&self, steps: &[Step]) -> Vec<PathId> {
        let paths = self.paths.borrow();
        let mut out = Vec::new();
        for &id in paths.keys() {
            if let Some(p) = self.path(id) {
                if matches(steps, &p) {
                    out.push(id);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// The entries of `paths` as `snapshot` sees them, optionally only of
    /// document `doc`, sorted by document then document order.
    pub async fn lookup(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        doc: Option<u64>,
    ) -> Result<Vec<Posting>> {
        let mut out = BTreeSet::new();
        for &p in paths {
            let mut prefix = p.to_be_bytes().to_vec();
            if let Some(d) = doc {
                prefix.extend_from_slice(&d.to_be_bytes());
            }
            let end = prefix_end(&prefix);
            for (k, _) in self
                .postings
                .range(&self.db, snapshot, &prefix, end.as_deref())
                .await?
            {
                if k.len() < 12 {
                    return Err(corrupt("short path index key"));
                }
                let mut d = [0u8; 8];
                d.copy_from_slice(&k[4..12]);
                let label = OrdPath::from_bytes(&k[12..])
                    .map_err(|e| corrupt(format!("bad label in path index: {e}")))?;
                out.insert(Posting {
                    doc: u64::from_be_bytes(d),
                    label,
                });
            }
        }
        Ok(out.into_iter().collect())
    }

    /// The nodes matching `steps`, as `snapshot` sees them.
    pub async fn find(
        &self,
        snapshot: &Snapshot,
        steps: &[Step],
        doc: Option<u64>,
    ) -> Result<Vec<Posting>> {
        let ids = self.match_paths(steps);
        self.lookup(snapshot, &ids, doc).await
    }
}

/// Whether the stored path `path` matches the query `steps`.
fn matches(steps: &[Step], path: &[PathStep]) -> bool {
    match (steps.split_first(), path.split_first()) {
        (None, None) => true,
        (None, Some(_)) | (Some(_), None) => false,
        (Some((s, rest_s)), Some((p, rest_p))) => {
            let here = s.kind == p.kind && s.name.matches(p) && matches(rest_s, rest_p);
            if here {
                return true;
            }
            // `//` may skip an element and try again below it.
            s.axis == StepAxis::Descendant && p.kind == NodeTest::Element && matches(steps, rest_p)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(l: &str) -> PathStep {
        PathStep {
            kind: NodeTest::Element,
            uri: String::new(),
            local: l.into(),
        }
    }

    fn step(axis: StepAxis, kind: NodeTest, l: Option<&str>) -> Step {
        Step {
            axis,
            kind,
            name: NameTest {
                uri: None,
                local: l.map(str::to_owned),
            },
        }
    }

    #[test]
    fn path_matching() {
        let p = vec![el("TEI"), el("text"), el("entry"), el("lemma")];
        let d = StepAxis::Descendant;
        let c = StepAxis::Child;
        let e = NodeTest::Element;
        assert!(matches(&[step(d, e, Some("lemma"))], &p));
        assert!(matches(
            &[step(d, e, Some("entry")), step(c, e, Some("lemma"))],
            &p
        ));
        assert!(!matches(
            &[step(d, e, Some("text")), step(c, e, Some("lemma"))],
            &p
        ));
        assert!(matches(
            &[step(d, e, Some("text")), step(d, e, Some("lemma"))],
            &p
        ));
        assert!(matches(
            &[
                step(c, e, Some("TEI")),
                step(c, e, None),
                step(c, e, None),
                step(c, e, Some("lemma"))
            ],
            &p
        ));
        assert!(!matches(&[step(c, e, Some("lemma"))], &p));
        let mut a = p.clone();
        a.push(PathStep {
            kind: NodeTest::Attribute,
            uri: String::new(),
            local: "num".into(),
        });
        assert!(matches(
            &[
                step(d, e, Some("lemma")),
                step(c, NodeTest::Attribute, Some("num"))
            ],
            &a
        ));
        assert!(!matches(&[step(d, NodeTest::Attribute, Some("lemma"))], &a));
    }
}
