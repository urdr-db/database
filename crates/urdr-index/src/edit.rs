//! Which nodes an edit touches, for the indexes (work package U-08,
//! decision `partial-writes`).
//!
//! The node store says which nodes of a document differ between two
//! versions ([`Changes`]). What an index holds of a node can depend on
//! more than the node: its path on the names of the elements above it, its
//! value and the keys of a range index on what is inside it. [`DocEdit`]
//! finds the nodes whose entries may differ, so that each index works out
//! only those, for both versions, and writes only what is not the same.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use urdr_io::Fs;
use urdr_nodestore::{Changes, OrdPath, StoredDocument};
use urdr_txn::Snapshot;
use urdr_xdm::{NodeKey, NodeKind, TreeSource};

use crate::path::{NodeTest, PathId, PathIndex, PathStep, Result, Step, corrupt};
use crate::range::{KeyEvaluator, RangeIndexHandle};
use crate::value::ValueIndex;

/// The namespace of `xml:lang`.
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// Two versions of a document and the nodes whose index entries may
/// differ between them.
///
/// The versions may be the same part of the document, read around the
/// nodes an edit changed ([`StoredDocument::whole_parts`]);
/// [`reach`](Self::reach) says whether that part is enough.
#[derive(Debug)]
pub struct DocEdit {
    pub(crate) old: Arc<StoredDocument>,
    pub(crate) new: Arc<StoredDocument>,
    /// The elements and attributes that are new, gone, or have another
    /// path because their own name or one above them changed.
    pub(crate) moved: BTreeSet<OrdPath>,
    /// The elements and attributes whose string value may differ, and the
    /// moved ones.
    pub(crate) valued: BTreeSet<OrdPath>,
    /// The elements and attributes with any change in their subtree, and
    /// the moved ones.
    pub(crate) around: BTreeSet<OrdPath>,
    /// Whether namespace declarations changed, which every node below
    /// may tell.
    pub(crate) namespaces: bool,
    /// Whether the text an index of units reads may differ.
    text: bool,
    /// The elements whose own `xml:lang` changed: it holds for all text
    /// inside them that has none of its own.
    langs: BTreeSet<OrdPath>,
}

/// The kind of node `label` of `doc`, if it is there.
fn node(doc: &StoredDocument, label: &OrdPath) -> Option<(NodeKey, NodeKind)> {
    let k = doc.find(label)?;
    Some((k, doc.kind(k)))
}

fn is_named(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Element | NodeKind::Attribute)
}

/// Adds the elements and attributes in the subtree of `top`, and `top`.
fn add_subtree(doc: &StoredDocument, top: NodeKey, to: &mut BTreeSet<OrdPath>) {
    let mut stack = vec![top];
    while let Some(k) = stack.pop() {
        if !is_named(doc.kind(k)) {
            continue;
        }
        to.extend(doc.label(k).cloned());
        let mut a = doc.first_attribute(k);
        while let Some(x) = a {
            to.extend(doc.label(x).cloned());
            a = doc.next_attribute(x);
        }
        let mut c = doc.first_child(k);
        while let Some(x) = c {
            stack.push(x);
            c = doc.next_sibling(x);
        }
    }
}

/// Whether attribute `k` gives the language of the text in its element.
fn is_lang(doc: &StoredDocument, k: NodeKey) -> bool {
    doc.name(k)
        .is_none_or(|q| q.namespace() == Some(XML_NS) && q.local_name() == "lang")
}

/// Whether attribute `k` can change how text is cut into words: `xml:lang`
/// and the `break` of milestones.
fn shapes_text(doc: &StoredDocument, k: NodeKey) -> bool {
    is_lang(doc, k)
        || doc.name(k).is_none_or(|q| {
            q.namespace().unwrap_or_default().is_empty() && q.local_name() == "break"
        })
}

impl DocEdit {
    /// The nodes touched when `old` became `new`, which differ by
    /// `changes`.
    pub fn new(old: Arc<StoredDocument>, new: Arc<StoredDocument>, changes: &Changes) -> Self {
        let mut out = Self {
            old,
            new,
            moved: BTreeSet::new(),
            valued: BTreeSet::new(),
            around: BTreeSet::new(),
            namespaces: false,
            text: false,
            langs: BTreeSet::new(),
        };
        // The elements around a change, each found once.
        let mut above: BTreeSet<OrdPath> = BTreeSet::new();
        for label in changes.labels() {
            let (a, b) = (node(&out.old, label), node(&out.new, label));
            let kind = |n: Option<(NodeKey, NodeKind)>| n.map(|(_, k)| k);
            let is = |k: NodeKind| [kind(a), kind(b)].iter().flatten().all(|x| *x == k);
            let named = [kind(a), kind(b)].into_iter().flatten().any(is_named);
            if named {
                out.around.insert(label.clone());
                out.valued.insert(label.clone());
                match (a, b) {
                    (Some((x, ka)), Some((y, kb))) if ka == kb => {
                        if out.old.name(x) != out.new.name(y) {
                            add_subtree(&out.old, x, &mut out.moved);
                            add_subtree(&out.new, y, &mut out.moved);
                        } else if ka == NodeKind::Element {
                            out.namespaces = true;
                        }
                    }
                    _ => {
                        out.moved.insert(label.clone());
                    }
                }
            }
            // Comments and processing instructions are in no string value,
            // and an attribute's is its own.
            let quiet = is(NodeKind::Comment) || is(NodeKind::ProcessingInstruction);
            let attribute = is(NodeKind::Attribute);
            if attribute {
                out.text |= a.is_some_and(|(k, _)| shapes_text(&out.old, k))
                    || b.is_some_and(|(k, _)| shapes_text(&out.new, k));
                if a.is_some_and(|(k, _)| is_lang(&out.old, k))
                    || b.is_some_and(|(k, _)| is_lang(&out.new, k))
                {
                    out.langs.extend(label.parent());
                }
            } else if !quiet {
                out.text = true;
            }
            let mut up = label.parent();
            while let Some(p) = up.filter(|p| p.parent_len().is_some()) {
                let known = !out.around.insert(p.clone());
                let valued = !quiet && !attribute;
                if known && (!valued || above.contains(&p)) {
                    break;
                }
                if valued {
                    above.insert(p.clone());
                }
                up = p.parent();
            }
        }
        out.valued.extend(above);
        out.valued.extend(out.moved.iter().cloned());
        out.around.extend(out.moved.iter().cloned());
        out
    }

    /// Whether the words of every unit of a full-text index on elements
    /// are the same in both versions, for certain.
    pub fn same_text(&self) -> bool {
        !self.text
    }

    /// The nodes with a path that matches any of `targets` whose content
    /// may differ between the versions, for an index that reads their
    /// text: those before and those after, each in document order.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn matching<F: Fs + Clone>(
        &self,
        paths: &PathIndex<F>,
        targets: &[Vec<Step>],
    ) -> Result<(Vec<OrdPath>, Vec<OrdPath>)> {
        let mut out = Vec::with_capacity(2);
        for doc in [&self.old, &self.new] {
            let mut below = BTreeSet::new();
            for label in &self.langs {
                if let Some(k) = doc.find(label) {
                    add_subtree(doc, k, &mut below);
                }
            }
            let mut at = Paths::new(paths, doc);
            let mut found = Vec::new();
            for label in self.around.union(&below) {
                if let Some(path) = at.of(label).await? {
                    found.push((path, label));
                }
            }
            // Once every path is in the summary.
            let ids: HashSet<PathId> = targets.iter().flat_map(|t| paths.match_paths(t)).collect();
            let found = found.into_iter().filter(|(p, _)| ids.contains(p));
            out.push(found.map(|(_, l)| l.clone()).collect());
        }
        let after = out.pop().unwrap_or_default();
        Ok((out.pop().unwrap_or_default(), after))
    }

    /// The version before.
    pub fn old(&self) -> &Arc<StoredDocument> {
        &self.old
    }

    /// The version after.
    pub fn new_version(&self) -> &Arc<StoredDocument> {
        &self.new
    }
}

/// How much of a document the indexes need to follow an edit that was made
/// from only parts of it ([`DocEdit::reach`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// What the edit has.
    Enough,
    /// These nodes with their subtrees, in document order.
    Parts(Vec<OrdPath>),
    /// All of it.
    Whole,
}

impl DocEdit {
    /// The elements around the changes of which this edit, read in parts,
    /// has only some of the content, in document order.
    fn cut_off(&self) -> BTreeSet<OrdPath> {
        let mut out = BTreeSet::new();
        for top in self.old.whole_parts() {
            let mut up = top.parent();
            while let Some(p) = up.filter(|p| self.around.contains(p)) {
                up = p.parent();
                out.insert(p);
            }
        }
        out
    }

    /// How much of the document the path index, `values`, `ranges` and
    /// the full-text indexes of the units with paths `units` need for
    /// this edit. `values` is `None` for a collection without a value
    /// index, or one that is built later. What an index says of an
    /// element may depend on all of its content: its value, the key of a
    /// range index on it, or its words.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn reach<F: Fs + Clone>(
        &self,
        snapshot: &Snapshot,
        paths: &PathIndex<F>,
        values: Option<&ValueIndex<F>>,
        ranges: &[Rc<RangeIndexHandle>],
        units: &[Vec<Step>],
        eval: &dyn KeyEvaluator,
    ) -> Result<Reach> {
        if !self.old.is_partial() {
            return Ok(Reach::Enough);
        }
        let below = |i: &Rc<RangeIndexHandle>| {
            let mut fields = i.def().fields.iter();
            fields.all(|f| eval.reads_subtree_only(&f.expr))
        };
        if !ranges.is_empty() && (self.namespaces || !ranges.iter().all(below)) {
            return Ok(Reach::Whole);
        }
        let targets: Vec<PathId> = ranges
            .iter()
            .map(|i| &i.def().target)
            .chain(units)
            .flat_map(|target| paths.match_paths(target))
            .collect();
        let mut at = Paths::new(paths, &self.old);
        let mut parts: Vec<OrdPath> = Vec::new();
        let inside = |parts: &[OrdPath], l: &OrdPath| {
            let last = parts.last();
            last.is_some_and(|p| l.as_bytes().starts_with(p.as_bytes()))
        };
        for label in self.cut_off() {
            if inside(&parts, &label) {
                continue;
            }
            let path = at
                .of(&label)
                .await?
                .ok_or_else(|| corrupt(format!("node {label} vanished")))?;
            let whole = targets.contains(&path)
                || (!units.is_empty() && self.langs.contains(&label))
                || match values {
                    Some(v) => !v.wraps(snapshot, path, self, &label).await?,
                    None => false,
                };
            if whole {
                if label.depth() <= 1 {
                    return Ok(Reach::Whole);
                }
                parts.push(label);
            }
        }
        if parts.is_empty() {
            return Ok(Reach::Enough);
        }
        parts.extend(self.old.whole_parts().iter().cloned());
        parts.sort_unstable();
        let mut out: Vec<OrdPath> = Vec::with_capacity(parts.len());
        for p in parts {
            if !inside(&out, &p) {
                out.push(p);
            }
        }
        Ok(Reach::Parts(out))
    }
}

/// The paths of single nodes of one version, found from their names and
/// those of the elements above them.
pub(crate) struct Paths<'a, F: Fs + Clone> {
    index: &'a PathIndex<F>,
    doc: &'a StoredDocument,
    known: HashMap<OrdPath, PathId>,
}

impl<'a, F: Fs + Clone> Paths<'a, F> {
    pub(crate) fn new(index: &'a PathIndex<F>, doc: &'a StoredDocument) -> Self {
        Self {
            index,
            doc,
            known: HashMap::new(),
        }
    }

    /// The path of element or attribute `label`, `None` when it is not in
    /// this version. New paths go into the summary.
    pub(crate) async fn of(&mut self, label: &OrdPath) -> Result<Option<PathId>> {
        if self.doc.find(label).is_none() {
            return Ok(None);
        }
        // The nodes from here up to one whose path is known.
        let mut below = Vec::new();
        let mut at = Some(label.clone());
        let mut path: PathId = 0;
        while let Some(l) = at {
            let Some(parent) = l.parent() else { break };
            if let Some(&p) = self.known.get(&l) {
                path = p;
                break;
            }
            below.push(l);
            at = Some(parent);
        }
        for l in below.into_iter().rev() {
            let k = self
                .doc
                .find(&l)
                .ok_or_else(|| corrupt(format!("node {label} has no ancestor {l}")))?;
            let kind = match self.doc.kind(k) {
                NodeKind::Element => NodeTest::Element,
                NodeKind::Attribute => NodeTest::Attribute,
                _ => return Err(corrupt(format!("node {l} has no path"))),
            };
            let name = self
                .doc
                .name(k)
                .ok_or_else(|| corrupt(format!("node {l} has no name")))?;
            let step = PathStep {
                kind,
                uri: name.namespace().unwrap_or("").to_owned(),
                local: name.local_name().to_owned(),
            };
            path = self.index.intern(path, &step).await?;
            if kind == NodeTest::Element {
                self.known.insert(l, path);
            }
        }
        Ok(Some(path))
    }
}

/// Changes to lists by their head ([`crate::lists`]).
pub(crate) type HeadChanges = BTreeMap<Vec<u8>, crate::lists::ListChanges>;
