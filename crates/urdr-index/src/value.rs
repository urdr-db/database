//! The automatic path-value index (P1-14b, decisions 24, 42 and 74).
//!
//! Elements and attributes are filed under their path ID and their string
//! value, so `//lemma[. = 'všemír']` and prefix searches are one range
//! read.
//!
//! Nodes are filed by their folded value ([`urdr_collation::fold`],
//! decision 43: accents removed, case folded), so `vsemir` and `VŠEMÍR`
//! find `všemír`. The nodes of one document with the same path and folded
//! value share one entry (decision `value-index-lists`): its key holds the first node's
//! label, its value a list of the nodes, each with its exact value when
//! that differs from the folded one. An exact lookup reads the folded key
//! and compares the exact values. Keys and stored
//! values hold at most [`MAX_KEY_VALUE`] bytes; a lookup that only matches
//! the first bytes of a longer value reports the node as a candidate the
//! caller must re-check against the document.
//!
//! An element that only wraps other elements (its own text is whitespace,
//! such as `entry` or `form` in a dictionary) gets a marker instead of its
//! value, because its string value is all its children's text run together.
//! Every lookup on its path returns the marker as a candidate to re-check.
//! A document's markers on one path also share an entry.
//!
//! The fold version and the entry layout are stored with the index, and
//! the catalog rebuilds the index when either changes.

use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};

use urdr_collation::{FOLD_VERSION, FoldedBound, fold, fold_into, fold_prefix};
use urdr_io::{DirectIo, File, Fs, IO_ALIGN, IoBuf, OpenOptions};
use urdr_nodestore::record::{Body, Record};
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::{Database, Rebuild, Snapshot, Txn, VTree, prefix_end};
use urdr_xdm::{NodeKind, TreeSource};

use crate::check::{Compared, Ordered, Records, Tally};
use crate::edit::{DocEdit, HeadChanges, Paths};
use crate::lists;
use crate::path::{
    IndexError, LIST_BYTES, PathId, PathIndex, Posting, Result, Step, corrupt, fits, put_label,
    put_varint, varint,
};
use crate::pipeline::{self, BuildDoc, Pipeline, PipelineFailed};
use crate::sort::Sorter;

/// Most bytes of a value kept in a key or an entry.
pub const MAX_KEY_VALUE: usize = 200;

/// Bytes of entries a [`ValueIndex::rebuild`] sorts in memory before it
/// writes them to a run file.
pub const REBUILD_MEMORY: usize = 64 << 20;

/// Which form of the value a lookup compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyForm {
    /// The string value as stored.
    Exact,
    /// The value folded by [`urdr_collation::fold`]: accents removed and
    /// case folded. Lookups fold their input the same way.
    Folded,
}

/// Key byte after the path ID: an entry keyed by the folded value.
const VALUE_ENTRY: u8 = 1;
/// Key byte after the path ID: a wrapper element's marker.
const WRAPPER_MARKER: u8 = 2;
/// Key byte after the path ID: an entry keyed by the folded value, for
/// values that may sort before what their folded keys say
/// ([`FoldedBound::breaks`]): filed apart so that a lookup that stops
/// early ([`ValueIndex::starts_with_until`]) still reads them all.
const APART_ENTRY: u8 = 3;

/// Entry flag: the key holds only the first [`MAX_KEY_VALUE`] bytes of the
/// folded value.
const TRUNCATED: u8 = 1;
/// Entry flag: the exact value differs from the folded one and follows the
/// flag byte.
const HAS_EXACT: u8 = 2;
/// Entry flag: the stored exact value holds only its first
/// [`MAX_KEY_VALUE`] bytes.
const EXACT_TRUNCATED: u8 = 4;

/// Key in the meta tree holding the fold version and entry layout the
/// entries were built with.
const FOLD_VERSION_KEY: &[u8] = b"fold-version";
/// Version of the entry layout: 2 was one folded entry per node and
/// wrapper markers (decision 74); 3 shares an entry among the nodes of a
/// document with the same path and folded value (decision `value-index-lists`);
/// 4 files the values that break the folded bound apart (decision
/// `prefix-early-stop`).
const LAYOUT_VERSION: u32 = 4;

fn built_with() -> [u8; 8] {
    let mut v = [0u8; 8];
    v[..4].copy_from_slice(&FOLD_VERSION.to_le_bytes());
    v[4..].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    v
}

/// One node found by a value lookup.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ValueHit {
    /// The node.
    pub posting: Posting,
    /// `true` when the index held enough of the value to decide, so the
    /// match is certain; `false` when the caller must compare the node's
    /// value in the document (a long value, or a wrapper element).
    pub certain: bool,
}

/// Cuts `v` to at most [`MAX_KEY_VALUE`] bytes on a character boundary.
fn cut(v: &str) -> (&str, bool) {
    if v.len() <= MAX_KEY_VALUE {
        return (v, false);
    }
    let mut end = MAX_KEY_VALUE;
    while !v.is_char_boundary(end) {
        end -= 1;
    }
    (&v[..end], true)
}

/// Appends `v` so that it sorts like `v` and ends unambiguously: `0x00`
/// becomes `0x00 0xFF`, and the end is `0x00 0x00`.
fn put_escaped(out: &mut Vec<u8>, v: &[u8]) {
    for &b in v {
        out.push(b);
        if b == 0 {
            out.push(0xFF);
        }
    }
}

/// The start of the keys of entries of `kind` ([`VALUE_ENTRY`] or
/// [`APART_ENTRY`]) on `path` whose folded value starts with `v`.
fn value_prefix(kind: u8, path: PathId, v: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(8 + v.len());
    k.extend_from_slice(&path.to_be_bytes());
    k.push(kind);
    put_escaped(&mut k, v);
    k
}

/// Appends `doc` so that it sorts like the number and takes few bytes: a
/// length byte, then the big-endian bytes without leading zeros.
fn put_doc(out: &mut Vec<u8>, doc: u64) {
    let b = doc.to_be_bytes();
    let skip = b.iter().take_while(|&&x| x == 0).count();
    out.push((8 - skip) as u8);
    out.extend_from_slice(&b[skip..]);
}

/// Reads a document ID written by [`put_doc`]; returns it and the rest.
fn take_doc(b: &[u8]) -> Result<(u64, &[u8])> {
    let n = usize::from(*b.first().ok_or_else(|| corrupt("short value index key"))?);
    if n > 8 || b.len() < 1 + n {
        return Err(corrupt("bad document ID in value index key"));
    }
    let mut d = [0u8; 8];
    d[8 - n..].copy_from_slice(&b[1..=n]);
    Ok((u64::from_be_bytes(d), &b[1 + n..]))
}

/// The part of an entry key before the first label: path, folded value
/// and document.
fn entry_head(kind: u8, path: PathId, v: &[u8], doc: u64) -> Vec<u8> {
    let mut k = value_prefix(kind, path, v);
    k.extend_from_slice(&[0, 0]);
    put_doc(&mut k, doc);
    k
}

fn marker_prefix(path: PathId) -> Vec<u8> {
    let mut k = Vec::with_capacity(16);
    k.extend_from_slice(&path.to_be_bytes());
    k.push(WRAPPER_MARKER);
    k
}

fn marker_head(path: PathId, doc: u64) -> Vec<u8> {
    let mut k = marker_prefix(path);
    put_doc(&mut k, doc);
    k
}

fn label(b: &[u8]) -> Result<OrdPath> {
    OrdPath::from_bytes(b).map_err(|e| corrupt(format!("bad label in value index: {e}")))
}

/// One node of an entry: its label, flags and stored exact value (empty
/// unless the flags have [`HAS_EXACT`]).
#[cfg(test)]
type Node<'a> = (OrdPath, u8, &'a [u8]);

/// Hands each node of an entry whose key ends in `first` to `f`: the
/// first node, then those of the list in the value. Each node is its label
/// (after the first, as shared prefix and rest), its flags and, with
/// [`HAS_EXACT`], the length and bytes of its exact value. A marker entry
/// (`marker`) holds labels only. Nodes before a damaged one have been
/// handed over when the error comes.
fn each_node<'a>(
    first: &[u8],
    v: &'a [u8],
    marker: bool,
    mut f: impl FnMut(OrdPath, u8, &'a [u8]),
) -> Result<()> {
    let short = || corrupt("value index entry is cut short");
    // The label of the node before, from the second node on; the first
    // node's is `first` itself, so a single node copies nothing.
    let mut prev = Vec::new();
    let mut later = false;
    let mut at = 0;
    loop {
        let bytes: &[u8] = if later {
            let shared = varint(v, &mut at)?;
            let len = varint(v, &mut at)?;
            let rest = v.get(at..at + len).ok_or_else(short)?;
            if prev.is_empty() {
                prev.extend_from_slice(first);
            }
            if shared > prev.len() {
                return Err(corrupt("value index entry shares more than its label"));
            }
            prev.truncate(shared);
            prev.extend_from_slice(rest);
            at += len;
            &prev
        } else {
            first
        };
        let (flags, exact) = if marker {
            (0, &v[..0])
        } else {
            let flags = *v.get(at).ok_or_else(short)?;
            at += 1;
            if flags & HAS_EXACT != 0 {
                let len = varint(v, &mut at)?;
                let e = v.get(at..at + len).ok_or_else(short)?;
                at += len;
                (flags, e)
            } else {
                (flags, &v[..0])
            }
        };
        f(label(bytes)?, flags, exact);
        later = true;
        if at >= v.len() {
            return Ok(());
        }
    }
}

/// The nodes of an entry, as [`each_node`] hands them over.
#[cfg(test)]
fn nodes_of<'a>(first: &[u8], v: &'a [u8], marker: bool) -> Result<Vec<Node<'a>>> {
    let mut out = Vec::new();
    each_node(first, v, marker, |label, flags, exact| {
        out.push((label, flags, exact));
    })?;
    Ok(out)
}

/// An entry key after the path: folded value, document, first label's
/// bytes.
type KeyParts<'a> = (Cow<'a, [u8]>, u64, &'a [u8]);

/// Splits an entry key after the path: (folded value, document, first
/// label's bytes). The value is borrowed from the key unless it holds a
/// `0x00` byte, which the key escapes.
fn split_key(k: &[u8]) -> Result<KeyParts<'_>> {
    let mut value: Option<Vec<u8>> = None;
    let mut i = 5;
    while i + 1 < k.len() {
        if k[i] == 0 {
            if k[i + 1] == 0 {
                let (doc, label) = take_doc(&k[i + 2..])?;
                let value = match value {
                    Some(v) => Cow::Owned(v),
                    None => Cow::Borrowed(k.get(5..i).unwrap_or_default()),
                };
                return Ok((value, doc, label));
            }
            value
                .get_or_insert_with(|| k.get(5..i).unwrap_or_default().to_vec())
                .push(0);
            i += 2;
        } else {
            if let Some(v) = value.as_mut() {
                v.push(k[i]);
            }
            i += 1;
        }
    }
    Err(corrupt("value index key has no terminator"))
}

/// A node's whole exact string value, from its entry: the stored exact
/// value, or the folded key when the two are the same; `None` when the
/// entry holds only the first [`MAX_KEY_VALUE`] bytes.
fn whole_value<'a>(folded_key: &'a [u8], flags: u8, exact: &'a [u8]) -> Option<&'a str> {
    let (bytes, cut) = if flags & HAS_EXACT != 0 {
        (exact, flags & EXACT_TRUNCATED != 0)
    } else {
        (folded_key, flags & TRUNCATED != 0)
    };
    if cut {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

/// The start of the exact value an entry holds when it holds only the
/// first [`MAX_KEY_VALUE`] bytes of it: `None` when it holds all of it.
fn value_start<'a>(folded_key: &'a [u8], flags: u8, exact: &'a [u8]) -> Option<&'a str> {
    let (bytes, cut) = if flags & HAS_EXACT != 0 {
        (exact, flags & EXACT_TRUNCATED != 0)
    } else {
        (folded_key, flags & TRUNCATED != 0)
    };
    if !cut {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s),
        Err(e) => std::str::from_utf8(bytes.get(..e.valid_up_to())?).ok(),
    }
}

/// What an entry holds of a hit's exact string value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitValue<'a> {
    /// All of it.
    Whole(&'a str),
    /// Only its first [`MAX_KEY_VALUE`] bytes or so: the value is longer.
    Start(&'a str),
    /// Nothing: a wrapper element's marker.
    Unknown,
}

impl<'a> HitValue<'a> {
    /// The whole value, if the entry holds it.
    pub fn whole(self) -> Option<&'a str> {
        match self {
            HitValue::Whole(v) => Some(v),
            _ => None,
        }
    }
}

/// Hands the nodes of entry `k`, `v` that `test` accepts to `f`, with
/// what the entry holds of their exact values, unless the entry is of
/// another document than `doc`.
fn take_entry<G: FnMut(ValueHit, HitValue<'_>)>(
    k: &[u8],
    v: &[u8],
    test: Test<'_>,
    doc: Option<u64>,
    f: &mut G,
) -> Result<()> {
    let (folded, d, first) = split_key(k)?;
    if doc.is_some_and(|x| x != d) {
        return Ok(());
    }
    each_node(first, v, false, |label, flags, exact| {
        if let Some(certain) = decide(test, &folded, flags, exact) {
            f(
                ValueHit {
                    posting: Posting { doc: d, label },
                    certain,
                },
                match whole_value(&folded, flags, exact) {
                    Some(v) => HitValue::Whole(v),
                    None => value_start(&folded, flags, exact)
                        .map_or(HitValue::Unknown, HitValue::Start),
                },
            );
        }
    })
}

/// The runs of bytes above `b` that [`FoldedBound::orders`] does not
/// order, as inclusive ranges.
fn unordered_after(b: u8) -> Vec<(u8, u8)> {
    let mut runs = Vec::new();
    let mut start = None;
    for x in b.saturating_add(1)..=u8::MAX {
        let free = !FoldedBound::orders(x);
        match (free, start) {
            (true, None) => start = Some(x),
            (false, Some(s)) => {
                runs.push((s, x - 1));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start.filter(|_| b < u8::MAX) {
        runs.push((s, u8::MAX));
    }
    runs
}

/// Asks whether a lookup may stop: given the last folded key read and
/// the length of the lookup's fixed prefix, it answers whether no key
/// from there on can still sort among the hits wanted
/// ([`ValueIndex::starts_with_until`]).
type Past<'a> = &'a mut dyn FnMut(&[u8], usize) -> bool;

/// Entries a lookup that can stop early reads first, and at most in one
/// batch after that ([`ValueIndex::starts_with_until`]).
const FIRST_BATCH: usize = 64;
const LAST_BATCH: usize = 4096;

/// How a lookup compares a node's value.
#[derive(Clone, Copy)]
enum Test<'a> {
    /// Folded value equals the folded query: the key decides.
    FoldedEq { long: bool },
    /// Folded value starts with the folded prefix: the key decides.
    FoldedPrefix { long: bool },
    /// Exact value equals this.
    ExactEq(&'a str),
    /// Exact value starts with this.
    ExactPrefix(&'a str),
}

/// What a lookup reads of one path: the entries whose folded key starts
/// with `key` (and ends there, when `whole`), tested with `test`, of
/// document `doc` if given.
#[derive(Clone, Copy)]
struct Lookup<'a> {
    key: &'a str,
    whole: bool,
    test: Test<'a>,
    doc: Option<u64>,
}

/// What one entry says about a test: no match, a certain match, or a
/// candidate the caller must re-check.
fn decide(test: Test<'_>, folded_key: &[u8], flags: u8, exact: &[u8]) -> Option<bool> {
    let truncated = flags & TRUNCATED != 0;
    // The exact value as stored, and whether it was cut.
    let (exact, exact_cut) = if flags & HAS_EXACT != 0 {
        (exact, flags & EXACT_TRUNCATED != 0)
    } else {
        (folded_key, truncated)
    };
    match test {
        Test::FoldedEq { long } => (truncated == long).then_some(!truncated),
        Test::FoldedPrefix { long } => (!long || truncated).then_some(!long),
        Test::ExactEq(q) => {
            let q = q.as_bytes();
            if exact_cut {
                // The value is longer than the stored part: only a query as
                // long that starts with it can match.
                (q.len() > MAX_KEY_VALUE && q.starts_with(exact)).then_some(false)
            } else {
                (q == exact).then_some(true)
            }
        }
        Test::ExactPrefix(p) => {
            let p = p.as_bytes();
            if p.len() <= exact.len() {
                exact.starts_with(p).then_some(true)
            } else if exact_cut {
                p.starts_with(exact).then_some(false)
            } else {
                None
            }
        }
    }
}

/// The entries of `doc`, sorted by key: one per path and folded value
/// (or per path, for wrapper markers), split when a list grows past
/// [`LIST_BYTES`] or the next node would not fit in the entry ([`fits`]).
async fn entries_of<F: Fs + Clone>(
    paths: &PathIndex<F>,
    doc: &StoredDocument,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    entries_with(doc, paths.postings_of(doc).await?)
}

/// [`entries_of`] `doc`, given the path of each of its elements and
/// attributes, in document order: needs no storage.
fn entries_with(
    doc: &StoredDocument,
    postings: Vec<(PathId, OrdPath)>,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    Ok(nodes_with(doc, postings)?.entries())
}

/// The nodes of [`entries_with`].
fn nodes_with(doc: &StoredDocument, postings: Vec<(PathId, OrdPath)>) -> Result<NodeArena> {
    let mut nodes = NodeArena::default();
    let id = doc.doc_id();
    // One pass over the records, in document order. The text of the
    // document goes into `text` as it comes, so an element's string value
    // is the text added between its start and its end.
    let mut postings = postings.into_iter();
    let mut text = String::new();
    let mut open: Vec<OpenElement> = Vec::new();
    for r in doc.records() {
        let Some(label) = &r.label else { continue };
        while open.last().is_some_and(|e| !e.label.is_ancestor_of(label)) {
            if let Some(e) = open.pop() {
                nodes.close(e, id, &text);
            }
        }
        match &r.body {
            Body::Element { .. } | Body::Attribute { .. } => {
                let (path, l) = postings
                    .next()
                    .filter(|(_, l)| l == label)
                    .ok_or_else(|| corrupt(format!("node {label} has no path")))?;
                if let Body::Attribute { value, .. } = &r.body {
                    nodes.value(path, id, l.as_bytes(), value);
                } else {
                    if let Some(parent) = open.last_mut() {
                        parent.has_element = true;
                    }
                    open.push(OpenElement {
                        label: l,
                        path,
                        start: text.len(),
                        has_element: false,
                        has_text: false,
                    });
                }
            }
            Body::Text(segments) => {
                let start = text.len();
                for s in segments {
                    text.push_str(s.chars());
                }
                let blank = text[start..]
                    .bytes()
                    .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'));
                if let Some(parent) = open.last_mut() {
                    parent.has_text |= !blank;
                }
            }
            _ => {}
        }
    }
    while let Some(e) = open.pop() {
        nodes.close(e, id, &text);
    }
    Ok(nodes)
}

/// The nodes of a document's entries, as [`value_entry`] gives them
/// (head, label, the node's bytes after its label), all in one buffer:
/// a document has a node per element and attribute, and a vector or two
/// each made most of the time spent on its entries.
#[derive(Default)]
struct NodeArena {
    buf: Vec<u8>,
    /// Where each node's head, label and rest start in `buf`, and where
    /// the node ends.
    nodes: Vec<[usize; 4]>,
    /// Room for folding a value.
    folded: String,
}

impl NodeArena {
    /// Adds the node of an element that ends: a wrapper marker if it
    /// holds only elements and whitespace, else its string value, the
    /// document's text from its start on.
    fn close(&mut self, e: OpenElement, doc: u64, text: &str) {
        if e.is_marker() {
            let head = self.buf.len();
            self.buf.extend_from_slice(&marker_head(e.path, doc));
            let label = self.buf.len();
            self.buf.extend_from_slice(e.label.as_bytes());
            let end = self.buf.len();
            self.push([head, label, end, end]);
        } else {
            self.value(e.path, doc, e.label.as_bytes(), &text[e.start..]);
        }
    }

    /// Adds the node of `value`, as [`value_entry`] gives it.
    fn value(&mut self, path: PathId, doc: u64, label: &[u8], value: &str) {
        let mut folded = std::mem::take(&mut self.folded);
        folded.clear();
        fold_into(value, &mut folded);
        let (f, truncated) = cut(&folded);
        let kind = if FoldedBound::breaks(value, &folded) {
            APART_ENTRY
        } else {
            VALUE_ENTRY
        };
        let head = self.buf.len();
        self.buf.extend_from_slice(&path.to_be_bytes());
        self.buf.push(kind);
        put_escaped(&mut self.buf, f.as_bytes());
        self.buf.extend_from_slice(&[0, 0]);
        put_doc(&mut self.buf, doc);
        let at = self.buf.len();
        self.buf.extend_from_slice(label);
        let rest = self.buf.len();
        let mut flags = if truncated { TRUNCATED } else { 0 };
        if value == folded {
            self.buf.push(flags);
        } else {
            let (v, exact_cut) = cut(value);
            flags |= HAS_EXACT;
            if exact_cut {
                flags |= EXACT_TRUNCATED;
            }
            self.buf.push(flags);
            put_varint(v.len(), &mut self.buf);
            self.buf.extend_from_slice(v.as_bytes());
        }
        self.push([head, at, rest, self.buf.len()]);
        self.folded = folded;
    }

    fn push(&mut self, node: [usize; 4]) {
        self.nodes.push(node);
    }

    /// Hands each node to `f` as its head, label and rest, sorted by
    /// them.
    fn each_sorted(mut self, mut f: impl FnMut(&[u8], &[u8], &[u8])) {
        let buf = &self.buf;
        let part = |n: &[usize; 4], i: usize| &buf[n[i]..n[i + 1]];
        // No head is a prefix of another (values end in `0x00 0x00`,
        // which escaping never writes inside; document IDs carry their
        // length), so this is key order, and labels within a head in
        // document order. Labels are unique, so no two nodes are equal.
        self.nodes.sort_unstable_by(|a, b| {
            part(a, 0)
                .cmp(part(b, 0))
                .then_with(|| part(a, 1).cmp(part(b, 1)))
                .then_with(|| part(a, 2).cmp(part(b, 2)))
        });
        for n in &self.nodes {
            f(part(n, 0), part(n, 1), part(n, 2));
        }
    }

    /// The entries of the nodes, sorted by key.
    fn entries(self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut g = Grouper::default();
        let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        self.each_sorted(|head, label, rest| out.extend(g.push(head, label, rest)));
        out.extend(g.finish());
        out
    }

    /// Where the nodes are filed.
    fn heads(self) -> Vec<Filed> {
        let mut heads = Heads::default();
        let mut out = Vec::new();
        self.each_sorted(|head, label, _| out.extend(heads.push(head, label)));
        out.extend(heads.finish());
        out
    }
}

/// The lists of one head to remove: the head, and the key of its only
/// node's entry. A head with several nodes may have its lists cut
/// anywhere, so they are looked for.
enum Filed {
    One(Vec<u8>),
    Many(Vec<u8>),
}

/// Gathers a document's nodes, sorted by head and label, into [`Filed`].
#[derive(Default)]
struct Heads {
    /// The key of the first node of the head, how much of it is the head,
    /// and whether there are more.
    open: Option<(Vec<u8>, usize, bool)>,
}

impl Heads {
    fn push(&mut self, head: &[u8], label: &[u8]) -> Option<Filed> {
        if let Some((k, len, more)) = &mut self.open
            && k[..*len] == *head
        {
            *more = true;
            return None;
        }
        let mut k = Vec::with_capacity(head.len() + label.len());
        k.extend_from_slice(head);
        k.extend_from_slice(label);
        let closed = self.finish();
        self.open = Some((k, head.len(), false));
        closed
    }

    fn finish(&mut self) -> Option<Filed> {
        let (mut k, len, more) = self.open.take()?;
        if more {
            k.truncate(len);
            return Some(Filed::Many(k));
        }
        Some(Filed::One(k))
    }
}

/// Groups a document's nodes, sorted by head and label, into entries:
/// a node joins the open entry while their heads match and the list has
/// room, else it opens the next. Hands back each entry once it is closed.
#[derive(Default)]
struct Grouper {
    open: Option<(Vec<u8>, Vec<u8>)>,
    head_len: usize,
    /// The last node's label.
    prev: Vec<u8>,
    more: Vec<u8>,
}

impl Grouper {
    fn push(&mut self, head: &[u8], l: &[u8], entry: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
        self.more.clear();
        put_label(&self.prev, l, &mut self.more);
        self.more.extend_from_slice(entry);
        let head_len = self.head_len;
        let closed = match &mut self.open {
            Some((k, list))
                if k[..head_len] == *head
                    && list.len() < LIST_BYTES
                    && fits(k, list, &self.more) =>
            {
                list.extend_from_slice(&self.more);
                None
            }
            open => {
                let mut k = Vec::with_capacity(head.len() + l.len());
                k.extend_from_slice(head);
                self.head_len = k.len();
                k.extend_from_slice(l);
                open.replace((k, entry.to_vec()))
            }
        };
        self.prev.clear();
        self.prev.extend_from_slice(l);
        closed
    }

    fn finish(self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.open
    }
}

/// Bytes of text [`ValueEntries`] keeps in memory before it moves the
/// oldest to a file.
const TEXT_MEMORY: usize = 32 << 20;

/// The text of a document read so far, from which the string values of
/// its open elements are cut. Past [`TEXT_MEMORY`] bytes the oldest text
/// moves to the file `~text-<name>` in the database directory, in blocks
/// the file's alignment allows, and comes back from there only for an
/// element whose value starts in it.
struct TextSpill<F: Fs> {
    fs: F,
    path: PathBuf,
    file: Option<F::File>,
    /// Bytes in the file; `mem` holds the text after them.
    spilled: u64,
    mem: Vec<u8>,
    budget: usize,
}

impl<F: Fs> TextSpill<F> {
    async fn new(fs: F, dir: &Path, name: &str, budget: usize) -> Result<Self> {
        let path = dir.join(format!("~text-{name}"));
        match fs.remove(&path).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error(e)),
        }
        Ok(Self {
            fs,
            path,
            file: None,
            spilled: 0,
            mem: Vec::new(),
            budget: budget.max(2 * IO_ALIGN),
        })
    }

    /// Bytes of text so far.
    fn len(&self) -> usize {
        self.spilled as usize + self.mem.len()
    }

    async fn push_str(&mut self, t: &str) -> Result<()> {
        self.mem.extend_from_slice(t.as_bytes());
        if self.mem.len() > self.budget {
            let n = (self.mem.len() - self.budget / 2) / IO_ALIGN * IO_ALIGN;
            if self.file.is_none() {
                let opts = OpenOptions {
                    create: true,
                    direct: DirectIo::Off,
                };
                let file = self.fs.open(&self.path, opts).await.map_err(io_error)?;
                file.set_len(0).await.map_err(io_error)?;
                self.file = Some(file);
            }
            if let Some(file) = &self.file {
                let mut io = IoBuf::with_len(n);
                io.as_mut_slice().copy_from_slice(&self.mem[..n]);
                let (_, r) = file.write_at(io, self.spilled).await;
                r.map_err(io_error)?;
            }
            self.mem.drain(..n);
            self.spilled += n as u64;
        }
        Ok(())
    }

    /// The text from byte `start` on.
    async fn from(&self, start: usize) -> Result<Cow<'_, str>> {
        let start = start as u64;
        let bytes: Cow<'_, [u8]> = if start >= self.spilled {
            Cow::Borrowed(&self.mem[(start - self.spilled) as usize..])
        } else {
            let file = self
                .file
                .as_ref()
                .ok_or_else(|| corrupt("spilled text has no file"))?;
            let from = start / IO_ALIGN as u64 * IO_ALIGN as u64;
            let len = usize::try_from(self.spilled - from)
                .map_err(|_| corrupt("spilled text too long"))?;
            let (io, r) = file.read_at(IoBuf::with_len(len), from).await;
            r.map_err(io_error)?;
            let mut v = io.as_slice()[(start - from) as usize..].to_vec();
            v.extend_from_slice(&self.mem);
            Cow::Owned(v)
        };
        match bytes {
            Cow::Borrowed(b) => std::str::from_utf8(b)
                .map(Cow::Borrowed)
                .map_err(|_| corrupt("text cut inside a character")),
            Cow::Owned(v) => String::from_utf8(v)
                .map(Cow::Owned)
                .map_err(|_| corrupt("text cut inside a character")),
        }
    }

    /// Removes the file, if any.
    async fn close(self) -> Result<()> {
        if let Some(file) = self.file {
            drop(file);
            self.fs.remove(&self.path).await.map_err(io_error)?;
        }
        Ok(())
    }
}

fn io_error(e: std::io::Error) -> IndexError {
    IndexError::Txn(urdr_txn::TxnError::Storage(e.into()))
}

/// The value index entries of one document, collected while it is
/// stored a batch of records at a time ([`ValueIndex::entries`]), so its
/// records never need to be in memory together. The entries are the
/// ones [`ValueIndex::add`] writes for the whole document. Each node's
/// entry goes to an external sorter; the document's text is kept for the
/// string values of the open elements, in memory up to 32 MB and in a
/// file beyond that, and an element's value is read whole only when the
/// element is not a wrapper.
pub struct ValueEntries<F: Fs + Clone> {
    doc: u64,
    sorter: Sorter<F>,
    text: TextSpill<F>,
    open: Vec<OpenElement>,
}

impl<F: Fs + Clone> fmt::Debug for ValueEntries<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValueEntries")
            .field("doc", &self.doc)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> ValueEntries<F> {
    /// Adds the next records of the document, in document order, with
    /// the path of each of their elements and attributes as
    /// [`PathEntries::push`](crate::PathEntries::push) returns them.
    ///
    /// # Errors
    /// Storage errors, or records that do not match their paths.
    pub async fn push(
        &mut self,
        records: &[Record],
        postings: Vec<(PathId, OrdPath)>,
    ) -> Result<()> {
        let id = self.doc;
        let mut postings = postings.into_iter();
        for r in records {
            let Some(label) = &r.label else { continue };
            while self
                .open
                .last()
                .is_some_and(|e| !e.label.is_ancestor_of(label))
            {
                if let Some(e) = self.open.pop() {
                    self.close(e).await?;
                }
            }
            match &r.body {
                Body::Element { .. } | Body::Attribute { .. } => {
                    let (path, l) = postings
                        .next()
                        .filter(|(_, l)| l == label)
                        .ok_or_else(|| corrupt(format!("node {label} has no path")))?;
                    if let Body::Attribute { value, .. } = &r.body {
                        self.add(value_entry(path, id, l, value)).await?;
                    } else {
                        if let Some(parent) = self.open.last_mut() {
                            parent.has_element = true;
                        }
                        self.open.push(OpenElement {
                            label: l,
                            path,
                            start: self.text.len(),
                            has_element: false,
                            has_text: false,
                        });
                    }
                }
                Body::Text(segments) => {
                    let mut blank = true;
                    for s in segments {
                        let t = s.chars();
                        blank &= t.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'));
                        self.text.push_str(t).await?;
                    }
                    if let Some(parent) = self.open.last_mut() {
                        parent.has_text |= !blank;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    async fn close(&mut self, e: OpenElement) -> Result<()> {
        let node = if e.is_marker() {
            (marker_head(e.path, self.doc), e.label, Vec::new())
        } else {
            let value = self.text.from(e.start).await?;
            value_entry(e.path, self.doc, e.label, &value)
        };
        self.add(node).await
    }

    async fn add(&mut self, (head, label, entry): (Vec<u8>, OrdPath, Vec<u8>)) -> Result<()> {
        // No head is a prefix of another, so head and label run together
        // sort as the pair does.
        let mut key = head;
        let head_len = key.len();
        key.extend_from_slice(label.as_bytes());
        let mut value = Vec::with_capacity(entry.len() + 2);
        put_varint(head_len, &mut value);
        value.extend_from_slice(&entry);
        self.sorter.push(&key, &value).await
    }

    /// Writes the entries in `txn`, in key order.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn add_to(self, values: &ValueIndex<F>, txn: &Txn<F>) -> Result<()> {
        let mut batch: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let write = async |batch: &mut Vec<(Vec<u8>, Vec<u8>)>| -> Result<()> {
            let keys: Vec<&[u8]> = batch.iter().map(|(k, _)| k.as_slice()).collect();
            values.entries.prefetch(txn.database(), &keys).await?;
            let items: Vec<(&[u8], &[u8])> = batch
                .iter()
                .map(|(k, v)| (k.as_slice(), v.as_slice()))
                .collect();
            values.entries.put_sorted(txn, &items).await?;
            batch.clear();
            Ok(())
        };
        self.each(async |k, v| {
            batch.push((k, v));
            if batch.len() >= WRITE_BATCH {
                write(&mut batch).await?;
            }
            Ok(())
        })
        .await?;
        write(&mut batch).await
    }

    /// Deletes the entries in `txn`, in key order: those of a document
    /// already stored, read again a batch of records at a time, to remove
    /// it. Entries that are not there are skipped, as
    /// [`ValueIndex::remove`] does.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn remove_from(self, values: &ValueIndex<F>, txn: &Txn<F>) -> Result<()> {
        let mut batch: Vec<Filed> = Vec::new();
        let mut heads = Heads::default();
        self.each_node(async |head, label, _| {
            batch.extend(heads.push(head, label));
            if batch.len() >= WRITE_BATCH {
                values
                    .remove_filed(txn, &std::mem::take(&mut batch))
                    .await?;
            }
            Ok(())
        })
        .await?;
        batch.extend(heads.finish());
        values.remove_filed(txn, &batch).await
    }

    /// Hands each entry to `f`, in key order, then removes the files.
    async fn each(self, mut f: impl AsyncFnMut(Vec<u8>, Vec<u8>) -> Result<()>) -> Result<()> {
        let mut g = Grouper::default();
        self.each_node(async |head, label, rest| {
            if let Some((k, v)) = g.push(head, label, rest) {
                f(k, v).await?;
            }
            Ok(())
        })
        .await?;
        if let Some((k, v)) = g.finish() {
            f(k, v).await?;
        }
        Ok(())
    }

    /// Hands each node to `f` as its head, label and rest, sorted by them,
    /// then removes the files.
    async fn each_node(
        mut self,
        mut f: impl AsyncFnMut(&[u8], &[u8], &[u8]) -> Result<()>,
    ) -> Result<()> {
        while let Some(e) = self.open.pop() {
            self.close(e).await?;
        }
        self.text.close().await?;
        let mut merged = self.sorter.finish().await?;
        while let Some((key, value)) = merged.next().await? {
            let mut at = 0;
            let head_len = varint(&value, &mut at)?;
            let entry = value
                .get(at..)
                .ok_or_else(|| corrupt("short sorted value entry"))?;
            let label = key
                .get(head_len..)
                .ok_or_else(|| corrupt("short sorted value entry"))?;
            OrdPath::from_bytes(label)
                .map_err(|e| corrupt(format!("bad label in sorted value entry: {e}")))?;
            f(&key[..head_len], label, entry).await?;
        }
        merged.close().await
    }
}

/// Entries [`ValueEntries::add_to`] prefetches and writes at a time.
const WRITE_BATCH: usize = 4096;

/// An element [`entries_of`] has seen the start of but not the end.
struct OpenElement {
    label: OrdPath,
    path: PathId,
    /// Where its text starts in the document's text.
    start: usize,
    /// Whether it has a child element.
    has_element: bool,
    /// Whether it has a child text node with more than whitespace.
    has_text: bool,
}

impl OpenElement {
    /// Whether it gets a wrapper marker rather than its value.
    fn is_marker(&self) -> bool {
        self.has_element && !self.has_text
    }
}

/// Where the flags and exact value of a node that start at `at` end.
fn value_end(v: &[u8], mut at: usize) -> Result<usize> {
    let short = || corrupt("value index entry is cut short");
    let flags = *v.get(at).ok_or_else(short)?;
    at += 1;
    if flags & HAS_EXACT != 0 {
        let len = varint(v, &mut at)?;
        at = at.checked_add(len).ok_or_else(short)?;
    }
    Ok(at)
}

/// The entry of element or attribute `label` of `doc`, on `path`, as
/// [`entries_with`] makes it: its head and the bytes after its label.
fn single_entry(doc: &StoredDocument, path: PathId, label: &OrdPath) -> Result<(Vec<u8>, Vec<u8>)> {
    let node = doc
        .find(label)
        .ok_or_else(|| corrupt(format!("node {label} vanished")))?;
    if doc.kind(node) == NodeKind::Element {
        // A wrapper holds elements and no text of its own but whitespace.
        let (mut element, mut text) = (false, false);
        let mut child = doc.first_child(node);
        while let Some(c) = child {
            match doc.kind(c) {
                NodeKind::Element => element = true,
                NodeKind::Text => {
                    text = doc
                        .string_value(c)
                        .bytes()
                        .any(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'));
                }
                _ => {}
            }
            if text {
                break;
            }
            child = doc.next_sibling(c);
        }
        if element && !text {
            return Ok((marker_head(path, doc.doc_id()), Vec::new()));
        }
    }
    let value = doc.string_value(node);
    let (head, _, rest) = value_entry(path, doc.doc_id(), label.clone(), &value);
    Ok((head, rest))
}

/// The entry of a node with string value `value`: its head, its label and
/// the bytes after the label.
fn value_entry(path: PathId, doc: u64, label: OrdPath, value: &str) -> (Vec<u8>, OrdPath, Vec<u8>) {
    let folded = fold(value);
    let (f, truncated) = cut(&folded);
    let mut entry = vec![if truncated { TRUNCATED } else { 0 }];
    if value != folded {
        let (v, exact_cut) = cut(value);
        entry[0] |= HAS_EXACT;
        if exact_cut {
            entry[0] |= EXACT_TRUNCATED;
        }
        put_varint(v.len(), &mut entry);
        entry.extend_from_slice(v.as_bytes());
    }
    let kind = if FoldedBound::breaks(value, &folded) {
        APART_ENTRY
    } else {
        VALUE_ENTRY
    };
    (entry_head(kind, path, f.as_bytes(), doc), label, entry)
}

/// The path-value index of one database.
pub struct ValueIndex<F: Fs + Clone> {
    db: Database<F>,
    entries: VTree,
    meta: VTree,
}

impl<F: Fs + Clone> fmt::Debug for ValueIndex<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValueIndex").finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> ValueIndex<F> {
    /// The first `limit` records of the index with a key at or after
    /// `from`, as stored, for a check ([`StoredValues`]).
    ///
    /// # Errors
    /// Storage errors.
    pub async fn stored(
        &self,
        snapshot: &Snapshot,
        from: &[u8],
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .entries
            .range_limit(&self.db, snapshot, from, None, limit)
            .await?)
    }

    /// The value index of `db`, creating its tree on first use.
    pub async fn open(db: &Database<F>) -> Result<Self> {
        Ok(Self {
            db: db.clone(),
            entries: VTree::named(db, "idx.value").await?,
            meta: VTree::named(db, "idx.value.meta").await?,
        })
    }

    /// Whether the entries visible in `snapshot` were built with the
    /// current [`FOLD_VERSION`] and entry layout. When not (a new
    /// database, a new fold or an older layout), the caller rebuilds the
    /// index with [`rebuild`](Self::rebuild) from every indexed document,
    /// then records [`mark_current`](Self::mark_current).
    pub async fn is_current(&self, snapshot: &Snapshot) -> Result<bool> {
        let v = self.meta.get(&self.db, snapshot, FOLD_VERSION_KEY).await?;
        Ok(v.as_deref() == Some(&built_with()[..]))
    }

    /// Records in `txn` that the entries match the current fold version
    /// and entry layout.
    pub async fn mark_current(&self, txn: &Txn<F>) -> Result<()> {
        self.meta.put(txn, FOLD_VERSION_KEY, &built_with()).await?;
        Ok(())
    }

    /// Deletes every entry in `txn`.
    pub async fn clear(&self, txn: &Txn<F>) -> Result<()> {
        for (k, _) in self
            .entries
            .range(&self.db, txn.snapshot(), &[], None)
            .await?
        {
            self.entries.delete(txn, &k).await?;
        }
        Ok(())
    }

    /// Indexes the values of every element and attribute of `doc` in `txn`.
    pub async fn add(
        &self,
        txn: &Txn<F>,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<()> {
        let entries = entries_of(paths, doc).await?;
        let keys: Vec<&[u8]> = entries.iter().map(|(k, _)| k.as_slice()).collect();
        self.entries.prefetch(txn.database(), &keys).await?;
        let items: Vec<(&[u8], &[u8])> = entries
            .iter()
            .map(|(k, v)| (k.as_slice(), v.as_slice()))
            .collect();
        self.entries.put_sorted(txn, &items).await?;
        Ok(())
    }

    /// Starts collecting the entries of document `doc` as its records
    /// arrive a batch at a time ([`ValueEntries`]), sorting what does not
    /// fit in `memory` bytes in run files in the database directory.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn entries(&self, doc: u64, memory: usize) -> Result<ValueEntries<F>> {
        self.entries_with_text(doc, memory, TEXT_MEMORY).await
    }

    /// [`entries`](Self::entries) keeping `text` bytes of text in memory.
    async fn entries_with_text(
        &self,
        doc: u64,
        memory: usize,
        text: usize,
    ) -> Result<ValueEntries<F>> {
        let fs = self.db.fs().clone();
        Ok(ValueEntries {
            doc,
            sorter: Sorter::named(fs.clone(), self.db.dir(), "values", memory).await?,
            text: TextSpill::new(fs, self.db.dir(), "values", text).await?,
            open: Vec::new(),
        })
    }

    /// Removes the entries of `doc` in `txn`. Entries that are not there
    /// (the collection had the index turned off) are skipped.
    pub async fn remove(
        &self,
        txn: &Txn<F>,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<()> {
        let filed = nodes_with(doc, paths.postings_of(doc).await?)?.heads();
        for batch in filed.chunks(WRITE_BATCH) {
            self.remove_filed(txn, batch).await?;
        }
        Ok(())
    }

    /// Removes the lists `filed` says.
    async fn remove_filed(&self, txn: &Txn<F>, filed: &[Filed]) -> Result<()> {
        let keys: Vec<&[u8]> = filed
            .iter()
            .map(|f| match f {
                Filed::One(k) | Filed::Many(k) => k.as_slice(),
            })
            .collect();
        self.entries.prefetch(txn.database(), &keys).await?;
        for f in filed {
            match f {
                Filed::One(k) => {
                    self.entries.delete(txn, k).await?;
                }
                Filed::Many(head) => lists::remove(&self.entries, txn, head).await?,
            }
        }
        Ok(())
    }

    /// Changes the entries of a document in `txn` to those of its new
    /// version: only the lists of nodes whose value, or whose kind of
    /// entry, is not the same are written.
    ///
    /// # Errors
    /// Storage errors, or damaged entries.
    pub async fn edit(&self, txn: &Txn<F>, paths: &PathIndex<F>, edit: &DocEdit) -> Result<()> {
        let mut old = Paths::new(paths, &edit.old);
        let mut new = Paths::new(paths, &edit.new);
        let mut heads = HeadChanges::new();
        for label in &edit.valued {
            let was = match old.of(label).await? {
                Some(p) => Some(single_entry(&edit.old, p, label)?),
                None => None,
            };
            let is = match new.of(label).await? {
                Some(p) => Some(single_entry(&edit.new, p, label)?),
                None => None,
            };
            if was == is {
                continue;
            }
            if let Some((head, _)) = was {
                heads.entry(head).or_default().insert(label.clone(), None);
            }
            if let Some((head, rest)) = is {
                heads
                    .entry(head)
                    .or_default()
                    .insert(label.clone(), Some(rest));
            }
        }
        for (head, changes) in &heads {
            let node_end = if head.get(4) == Some(&WRAPPER_MARKER) {
                lists::labels_only
            } else {
                value_end
            };
            lists::edit(&self.entries, txn, head, changes, node_end).await?;
        }
        Ok(())
    }

    /// Whether element `label`, on path `path`, only wraps other elements
    /// before and after `edit`, so that its entry is a marker that says
    /// nothing of what is inside. Before it, the index says so; after it,
    /// so does what `edit` has of it, which holds every child it added
    /// and, when it took one away, the nearest ones left.
    pub(crate) async fn wraps(
        &self,
        snapshot: &Snapshot,
        path: PathId,
        edit: &DocEdit,
        label: &OrdPath,
    ) -> Result<bool> {
        let head = marker_head(path, edit.old.doc_id());
        if single_entry(&edit.new, path, label)?.0 != head {
            return Ok(false);
        }
        let ends = lists::labels_only;
        lists::has(&self.entries, &self.db, snapshot, &head, label, ends).await
    }

    /// Starts building the whole index again from the documents
    /// (decision `bulk-import`), much faster than [`add`](Self::add) in a
    /// transaction: the entries are sorted, with what does not fit in
    /// `memory` bytes sorted in run files in the database directory, then
    /// written page by page and swapped in at once.
    ///
    /// No transaction can start until the returned [`ValueRebuild`] is
    /// finished or dropped.
    ///
    /// # Errors
    /// [`TxnError::Busy`](urdr_txn::TxnError::Busy) while a transaction
    /// runs, another rebuild or a backup is under way, or a snapshot older
    /// than the newest commit is in use; storage errors.
    pub async fn rebuild(&self, memory: usize) -> Result<ValueRebuild<F>> {
        // Claimed first: only one rebuild at a time uses the run files.
        let rebuild = self.entries.rebuild(&self.db).await?;
        let sorter = Sorter::new(self.db.fs().clone(), self.db.dir(), memory).await?;
        Ok(self.rebuilding(Some(rebuild), sorter))
    }

    /// Like [`rebuild`](Self::rebuild), but transactions are held off
    /// only from [`ValueRebuild::hold`] on, which
    /// [`finish`](ValueRebuild::finish) calls if nothing did: for a build
    /// that gathers the entries while it commits transactions of its own,
    /// as the one after a bulk import does for the full-text and range
    /// indexes it fills in the same pass over the documents. Until then
    /// the caller must see to it that the documents it adds do not
    /// change.
    ///
    /// Its run files, `~sort-build-N`, are its own, since other sorts may
    /// run in transactions before it holds them off; the caller must see
    /// to it that only one such rebuild runs at a time.
    ///
    /// # Errors
    /// Storage errors removing the runs an earlier sort left.
    pub async fn rebuild_later(&self, memory: usize) -> Result<ValueRebuild<F>> {
        let sorter = Sorter::named(self.db.fs().clone(), self.db.dir(), "build", memory).await?;
        Ok(self.rebuilding(None, sorter))
    }

    fn rebuilding(&self, rebuild: Option<Rebuild<F>>, sorter: Sorter<F>) -> ValueRebuild<F> {
        ValueRebuild {
            db: self.db.clone(),
            entries: self.entries,
            rebuild,
            sorter: Some(sorter),
            threads: pipeline::default_threads(),
            pipeline: None,
        }
    }

    /// Reads the entries of `path` whose folded key starts with `key`
    /// (followed by the terminator when `whole`), keeps those `test`
    /// accepts, and adds every wrapper marker on `path` as a candidate,
    /// all of document `doc` if given.
    /// Each hit goes to `f` with what the entry holds of the node's exact
    /// string value ([`HitValue`]): all of it, its start (a cut value), or
    /// nothing (a marker).
    /// The value is borrowed from the entry, so a caller that keeps few
    /// hits copies few values.
    ///
    /// With `past`, the entries are read in batches, and `past` is asked
    /// after each with the folded key of the last entry read. Once it says
    /// `true`, only the entries still to come whose folded key, at the
    /// first byte where it differs from that one, has a byte above `z`
    /// are read ([`ValueIndex::starts_with_until`]).
    async fn lookup<G: FnMut(ValueHit, HitValue<'_>)>(
        &self,
        snapshot: &Snapshot,
        path: PathId,
        q: Lookup<'_>,
        f: &mut G,
        past: Option<Past<'_>>,
    ) -> Result<()> {
        let Lookup {
            key,
            whole,
            test,
            doc,
        } = q;
        let range = |kind| {
            let mut from = value_prefix(kind, path, key.as_bytes());
            if whole {
                from.extend_from_slice(&[0, 0]);
            }
            let to = prefix_end(&from);
            (from, to)
        };
        // The values filed apart, all of them, then the others, which a
        // lookup that can stop reads in key order.
        let (from, to) = range(APART_ENTRY);
        for (k, v) in self
            .entries
            .range(&self.db, snapshot, &from, to.as_deref())
            .await?
        {
            take_entry(&k, &v, test, doc, f)?;
        }
        let (mut from, to) = range(VALUE_ENTRY);
        match past {
            None => {
                for (k, v) in self
                    .entries
                    .range(&self.db, snapshot, &from, to.as_deref())
                    .await?
                {
                    take_entry(&k, &v, test, doc, f)?;
                }
            }
            Some(past) => {
                let mut batch = FIRST_BATCH;
                loop {
                    let got = self
                        .entries
                        .range_limit(&self.db, snapshot, &from, to.as_deref(), batch)
                        .await?;
                    for (k, v) in &got {
                        take_entry(k, v, test, doc, f)?;
                    }
                    let Some((last, _)) = got.last().filter(|_| got.len() == batch) else {
                        break;
                    };
                    let (folded, _, _) = split_key(last)?;
                    if past(&folded, key.len()) {
                        // Only these can still sort before what was read:
                        // the entries that leave the last key, after the
                        // lookup's own prefix, for a byte the bound does
                        // not order.
                        for i in key.len()..folded.len() {
                            let at = value_prefix(VALUE_ENTRY, path, &folded[..i]);
                            for (lo, hi) in unordered_after(folded[i]) {
                                let mut from = at.clone();
                                from.push(lo);
                                let to = match hi.checked_add(1) {
                                    Some(next) => {
                                        let mut to = at.clone();
                                        to.push(next);
                                        Some(to)
                                    }
                                    None => prefix_end(&at),
                                };
                                for (k, v) in self
                                    .entries
                                    .range(&self.db, snapshot, &from, to.as_deref())
                                    .await?
                                {
                                    take_entry(&k, &v, test, doc, f)?;
                                }
                            }
                        }
                        break;
                    }
                    from.clone_from(last);
                    from.push(0);
                    batch = (batch * 2).min(LAST_BATCH);
                }
            }
        }
        let from = match doc {
            Some(d) => marker_head(path, d),
            None => marker_prefix(path),
        };
        let to = prefix_end(&from);
        for (k, v) in self
            .entries
            .range(&self.db, snapshot, &from, to.as_deref())
            .await?
        {
            let (d, first) = take_doc(k.get(5..).unwrap_or_default())?;
            each_node(first, &v, true, |label, _, _| {
                f(
                    ValueHit {
                        posting: Posting { doc: d, label },
                        certain: false,
                    },
                    HitValue::Unknown,
                );
            })?;
        }
        Ok(())
    }

    /// Nodes on `paths` whose string value equals `value`, sorted by
    /// document and document order. With [`KeyForm::Folded`], `value` is
    /// folded and compared with the folded node values. Hits that are not
    /// `certain` must be re-checked in the document.
    pub async fn eq(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        value: &str,
        form: KeyForm,
        doc: Option<u64>,
    ) -> Result<Vec<ValueHit>> {
        let mut hits = Vec::new();
        self.eq_each(snapshot, paths, value, form, doc, |h, _| hits.push(h))
            .await?;
        hits.sort();
        Ok(hits)
    }

    /// [`eq`](Self::eq), with each hit's whole exact string value where
    /// the index holds all of it (`None` for a value longer than
    /// [`MAX_KEY_VALUE`] bytes and for wrapper markers). The hits are not
    /// sorted: for each of `paths`, they come in the order of their
    /// folded values, then document and document order, and the wrapper
    /// markers last.
    pub async fn eq_valued(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        value: &str,
        form: KeyForm,
        doc: Option<u64>,
    ) -> Result<Vec<(ValueHit, Option<String>)>> {
        let mut out = Vec::new();
        self.eq_each(snapshot, paths, value, form, doc, |h, v| {
            out.push((h, v.map(str::to_owned)));
        })
        .await?;
        Ok(out)
    }

    /// [`eq_valued`](Self::eq_valued), handing each hit and its value to
    /// `f`, in the same order, instead of collecting them. The value is
    /// borrowed for the call, so a caller that keeps only some of the
    /// hits copies only their values.
    pub async fn eq_each(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        value: &str,
        form: KeyForm,
        doc: Option<u64>,
        mut f: impl FnMut(ValueHit, Option<&str>),
    ) -> Result<()> {
        let mut f = |h: ValueHit, v: HitValue<'_>| f(h, v.whole());
        let folded = fold(value);
        let (key, long) = cut(&folded);
        let test = match form {
            KeyForm::Exact => Test::ExactEq(value),
            KeyForm::Folded => Test::FoldedEq { long },
        };
        for &p in paths {
            // A folded value of 200 bytes or less only matches whole keys;
            // a longer one only cut keys, which the test sorts out.
            let q = Lookup {
                key,
                whole: true,
                test,
                doc,
            };
            self.lookup(snapshot, p, q, &mut f, None).await?;
        }
        Ok(())
    }

    /// Nodes on `paths` whose string value starts with `prefix`. With
    /// [`KeyForm::Folded`], the folded value must start with the folded
    /// `prefix`. Hits that are not `certain` must be re-checked in the
    /// document.
    pub async fn starts_with(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        prefix: &str,
        form: KeyForm,
        doc: Option<u64>,
    ) -> Result<Vec<ValueHit>> {
        let mut hits = Vec::new();
        self.starts_with_each(snapshot, paths, prefix, form, doc, |h, _| hits.push(h))
            .await?;
        hits.sort();
        Ok(hits)
    }

    /// [`starts_with`](Self::starts_with), with each hit's whole exact
    /// string value where the index holds all of it, unsorted, as
    /// [`eq_valued`](Self::eq_valued).
    pub async fn starts_with_valued(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        prefix: &str,
        form: KeyForm,
        doc: Option<u64>,
    ) -> Result<Vec<(ValueHit, Option<String>)>> {
        let mut out = Vec::new();
        self.starts_with_each(snapshot, paths, prefix, form, doc, |h, v| {
            out.push((h, v.map(str::to_owned)));
        })
        .await?;
        Ok(out)
    }

    /// [`starts_with_valued`](Self::starts_with_valued), handing each hit
    /// and its borrowed value to `f` instead of collecting them, as
    /// [`eq_each`](Self::eq_each).
    pub async fn starts_with_each(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        prefix: &str,
        form: KeyForm,
        doc: Option<u64>,
        mut f: impl FnMut(ValueHit, Option<&str>),
    ) -> Result<()> {
        let f = |h: ValueHit, v: HitValue<'_>| f(h, v.whole());
        self.starts_with_lookup(snapshot, paths, prefix, form, doc, f, None)
            .await
    }

    /// [`starts_with_each`](Self::starts_with_each), reading each path's
    /// entries in key order in batches and asking `past`, after each
    /// batch, with the folded key of the last entry read. Once `past` says
    /// `true`, the lookup hands over only the entries of that path still
    /// to come whose folded key, at the first byte where it differs from
    /// that one, has a byte above `z`, and the path's wrapper markers.
    ///
    /// A top-N lookup in a collation with a
    /// [`FoldedBound`](urdr_collation::FoldedBound) stops this way once no
    /// entry it skips can sort before the last of the first N. Unlike
    /// [`starts_with_each`](Self::starts_with_each), each hit comes with
    /// the start of a value the index holds only in part
    /// ([`HitValue::Start`]), so such a lookup can leave out long values
    /// whose start already sorts after the last of the first N.
    #[allow(clippy::too_many_arguments)]
    pub async fn starts_with_until(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        prefix: &str,
        form: KeyForm,
        doc: Option<u64>,
        f: impl FnMut(ValueHit, HitValue<'_>),
        mut past: impl FnMut(&[u8], usize) -> bool,
    ) -> Result<()> {
        self.starts_with_lookup(snapshot, paths, prefix, form, doc, f, Some(&mut past))
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn starts_with_lookup(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        prefix: &str,
        form: KeyForm,
        doc: Option<u64>,
        mut f: impl FnMut(ValueHit, HitValue<'_>),
        mut past: Option<Past<'_>>,
    ) -> Result<()> {
        let folded = match form {
            KeyForm::Exact => fold_prefix(prefix),
            KeyForm::Folded => fold(prefix),
        };
        let (key, long) = cut(&folded);
        let test = match form {
            KeyForm::Exact => Test::ExactPrefix(prefix),
            KeyForm::Folded => Test::FoldedPrefix { long },
        };
        for &p in paths {
            let q = Lookup {
                key,
                whole: false,
                test,
                doc,
            };
            // A shorter borrow of `past` for each path.
            let past: Option<Past<'_>> = match &mut past {
                Some(past) => Some(&mut **past),
                None => None,
            };
            self.lookup(snapshot, p, q, &mut f, past).await?;
        }
        Ok(())
    }

    /// Nodes matching the path `steps` whose value equals `value` in
    /// `form`.
    pub async fn find_eq(
        &self,
        snapshot: &Snapshot,
        paths: &PathIndex<F>,
        steps: &[Step],
        value: &str,
        form: KeyForm,
        doc: Option<u64>,
    ) -> Result<Vec<ValueHit>> {
        let ids = paths.match_paths(steps);
        self.eq(snapshot, &ids, value, form, doc).await
    }
}

fn finished() -> IndexError {
    corrupt("value index rebuild already finished")
}

fn helper_failed(e: PipelineFailed) -> IndexError {
    corrupt(e.to_string())
}

/// The document of an entry key.
fn doc_of(k: &[u8]) -> Result<u64> {
    match k.get(4) {
        Some(&VALUE_ENTRY | &APART_ENTRY) => Ok(split_key(k)?.1),
        Some(&WRAPPER_MARKER) => Ok(take_doc(&k[5..])?.0),
        _ => Err(corrupt("bad value index key")),
    }
}

/// Current entries read in key order while the index is rebuilt.
const OLD_BATCH: usize = 1024;

/// A rebuild of the value index in progress, from
/// [`ValueIndex::rebuild`] or [`ValueIndex::rebuild_later`]. Transactions
/// are held off from the start, or from [`hold`](Self::hold) on, until it
/// is dropped. Dropping it unfinished leaves the index as it was.
pub struct ValueRebuild<F: Fs + Clone> {
    db: Database<F>,
    entries: VTree,
    /// `None` until transactions are held off.
    rebuild: Option<Rebuild<F>>,
    /// `None` once finished.
    sorter: Option<Sorter<F>>,
    /// Threads finding documents' entries, the caller's included.
    threads: usize,
    /// Finds documents' entries on helper threads, once the first is
    /// added.
    pipeline: Option<EntryPipeline>,
}

/// Documents whose entries a [`ValueRebuild`] finds at once, at most:
/// each document's entries are sorted when the one this many after it is
/// added, or at the end.
const IN_FLIGHT: usize = 16;

/// A document's entries, as [`entries_of`] gives them.
type Entries = Vec<(Vec<u8>, Vec<u8>)>;

/// The value index entries of one document, found without storage
/// ([`DocValues::of`]), for [`ValueRebuild::push`].
pub struct DocValues(Entries);

impl fmt::Debug for DocValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocValues")
            .field("entries", &self.0.len())
            .finish()
    }
}

impl DocValues {
    /// The entries of `doc`, given the path of each of its elements and
    /// attributes in document order ([`PathTable::postings_of`]). Reads
    /// no storage, so a build runs it on helper threads. It takes the
    /// postings whole, so a build that needs them for other indexes too
    /// finds this one's entries last.
    ///
    /// # Errors
    /// Postings that are not those of `doc`.
    ///
    /// [`PathTable::postings_of`]: crate::PathTable::postings_of
    pub fn of(doc: &StoredDocument, postings: Vec<(PathId, OrdPath)>) -> Result<Self> {
        entries_with(doc, postings).map(Self)
    }

    /// The entries counted for a check ([`crate::check`]).
    ///
    /// # Errors
    /// None in practice: the entries were just made.
    pub fn tally(&self) -> Result<Tally> {
        let mut order = Ordered::default();
        let mut t = Tally::default();
        for (k, v) in &self.0 {
            t.merge(tally_entry(&mut order, k, v)?);
        }
        Ok(t)
    }
}

/// Counts the nodes of one entry: each with its path, the kind of entry,
/// the folded value, its label, flags and exact value.
fn tally_entry(order: &mut Ordered, k: &[u8], v: &[u8]) -> Result<Tally> {
    let kind = *k.get(4).ok_or_else(|| corrupt("short value index key"))?;
    let marker = match kind {
        WRAPPER_MARKER => true,
        VALUE_ENTRY | APART_ENTRY => false,
        _ => return Err(corrupt("unknown kind of value index entry")),
    };
    let (folded, first) = if marker {
        (Cow::Borrowed(&k[..0]), take_doc(&k[5..])?.1)
    } else {
        let (folded, _, first) = split_key(k)?;
        (folded, first)
    };
    let list = &k[..k.len() - first.len()];
    let mut t = Tally::default();
    let mut sorted = true;
    each_node(first, v, marker, |label, flags, exact| {
        sorted &= order.goes_on(list, label.as_bytes());
        t.add(&[&k[..5], &folded, label.as_bytes(), &[flags], exact]);
    })?;
    if sorted {
        Ok(t)
    } else {
        Err(corrupt("nodes are out of order in a value index entry"))
    }
}

/// Tallies the stored records of the value index ([`ValueIndex::stored`])
/// for a check ([`crate::check`]): every record once, in key order.
#[derive(Debug, Default)]
pub struct StoredValues(Ordered);

impl StoredValues {
    /// Tallies the next records.
    pub fn take(&mut self, records: &Records, into: &mut Compared) {
        for (k, v) in records {
            match (doc_of(k), tally_entry(&mut self.0, k, v)) {
                (Ok(doc), Ok(t)) => into.found(0, doc, t),
                (doc, Err(e)) => into.damage(0, doc.ok(), e.to_string()),
                (Err(e), _) => into.damage(0, None, e.to_string()),
            }
        }
    }
}

/// Finds documents' entries on helper threads.
type EntryPipeline = Pipeline<(), BuildDoc, Result<Entries>>;

impl<F: Fs + Clone> fmt::Debug for ValueRebuild<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValueRebuild").finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> ValueRebuild<F> {
    /// The snapshot to read the documents from, once transactions are
    /// held off: nothing commits from then until the rebuild ends.
    /// `None` before [`hold`](Self::hold).
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.rebuild.as_ref().map(Rebuild::snapshot)
    }

    /// Holds transactions off from now until the rebuild is dropped, if
    /// they are not yet, and returns the snapshot nothing can change
    /// until then: the newest. A rebuild started with
    /// [`ValueIndex::rebuild_later`] calls it once every transaction of
    /// its own is finished and no snapshot it took before them is in use.
    ///
    /// # Errors
    /// [`TxnError::Busy`](urdr_txn::TxnError::Busy) while a transaction
    /// runs, another rebuild or a backup is under way, or a snapshot older
    /// than the newest commit is in use; storage errors.
    pub async fn hold(&mut self) -> Result<&Snapshot> {
        let rebuild = match self.rebuild.take() {
            Some(r) => r,
            None => self.entries.rebuild(&self.db).await?,
        };
        Ok(self.rebuild.insert(rebuild).snapshot())
    }

    /// Adds the entries of one document, found already
    /// ([`DocValues::of`]): for a build that reads each document once for
    /// several indexes. The document must not change before the rebuild
    /// ends.
    ///
    /// # Errors
    /// Storage errors, including those of the run files.
    pub async fn push(&mut self, entries: DocValues) -> Result<()> {
        self.sort(entries.0).await
    }

    /// Adds the entries of `doc`, read from [`snapshot`](Self::snapshot),
    /// or from one that shows the same documents.
    ///
    /// The entries are found on helper threads while the next documents
    /// are added (decision `parallel-builds`), and sorted a fixed number
    /// of documents later whatever the number of threads, so the rebuild
    /// reads and writes the same storage in the same order.
    ///
    /// # Errors
    /// Storage errors, including those of the run files. Errors in
    /// finding the entries of an earlier document may come from a later
    /// call.
    pub async fn add(&mut self, paths: &PathIndex<F>, doc: impl Into<BuildDoc>) -> Result<()> {
        if self.sorter.is_none() {
            return Err(finished());
        }
        let threads = self.threads;
        let pipeline = self.pipeline.get_or_insert_with(|| {
            // Taken after the snapshot, so it knows every path the
            // documents use.
            let table = paths.table();
            Pipeline::new(
                threads,
                IN_FLIGHT,
                "urdr-index-values",
                move |_: &mut (), doc: BuildDoc| {
                    let doc = doc.decode()?;
                    entries_with(&doc, table.postings_of(&doc)?)
                },
            )
        });
        let done = pipeline.push(doc.into()).map_err(helper_failed)?;
        if let Some(entries) = done {
            self.sort(entries?).await?;
        }
        Ok(())
    }

    /// The same rebuild finding entries on up to `threads` threads, its
    /// caller's included: with one, all on the calling thread. By default
    /// as many as the machine runs at once, up to 8. The index is the same
    /// whatever the number.
    #[must_use]
    pub fn threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// Hands a document's entries to the sorter.
    async fn sort(&mut self, entries: Entries) -> Result<()> {
        let sorter = self.sorter.as_mut().ok_or_else(finished)?;
        for (k, v) in entries {
            sorter.push(&k, &v).await?;
        }
        Ok(())
    }

    /// Replaces every entry by those added, and returns when the new
    /// index is durable. Transactions stay held off until the
    /// `ValueRebuild` is dropped, as for [`Rebuild::finish`].
    ///
    /// # Errors
    /// A document added twice, a second call, or storage errors. The
    /// index keeps its old entries unless the swap itself was logged.
    pub async fn finish(&mut self) -> Result<()> {
        self.swap(None).await
    }

    /// Like [`finish`](Self::finish), but keeps the current entries of
    /// every document `keep` accepts, such as those of the collections
    /// that were not rebuilt.
    ///
    /// # Errors
    /// A document both kept and added, or one added twice; storage
    /// errors.
    pub async fn finish_keeping(&mut self, keep: impl Fn(u64) -> bool) -> Result<()> {
        self.swap(Some(&keep)).await
    }

    async fn swap(&mut self, keep: Option<&dyn Fn(u64) -> bool>) -> Result<()> {
        if let Some(mut pipeline) = self.pipeline.take() {
            while pipeline.pending() > 0 {
                let entries = pipeline.take_next().map_err(helper_failed)?;
                self.sort(entries?).await?;
            }
        }
        self.hold().await?;
        let sorter = self.sorter.take().ok_or_else(finished)?;
        let rebuild = self.rebuild.as_mut().ok_or_else(finished)?;
        let mut added = sorter.finish().await?;
        let merged = async {
            let mut old = OldEntries {
                db: &self.db,
                entries: self.entries,
                snapshot: rebuild.snapshot().clone(),
                batch: Vec::new().into_iter(),
                from: Some(Vec::new()),
            };
            let mut next_old = match keep {
                Some(keep) => old.next_kept(keep).await?,
                None => None,
            };
            let mut next_new = added.next().await?;
            loop {
                let take_old = match (&next_old, &next_new) {
                    (None, None) => return Ok(()),
                    (Some(_), None) => true,
                    (None, Some(_)) => false,
                    (Some((a, _)), Some((b, _))) if a == b => {
                        return Err(corrupt("a document is both kept and added"));
                    }
                    (Some((a, _)), Some((b, _))) => a < b,
                };
                if take_old {
                    if let (Some((k, v)), Some(keep)) = (next_old.take(), keep) {
                        rebuild.push(&k, &v).await?;
                        next_old = old.next_kept(keep).await?;
                    }
                } else if let Some((k, v)) = next_new.take() {
                    rebuild.push(&k, &v).await?;
                    next_new = added.next().await?;
                }
            }
        }
        .await;
        // The run files go whatever happened; the next sort would remove
        // them otherwise.
        let closed = added.close().await;
        merged?;
        closed?;
        rebuild.finish().await?;
        Ok(())
    }
}

/// The entries of the index before the rebuild, read in batches.
struct OldEntries<'a, F: Fs + Clone> {
    db: &'a Database<F>,
    entries: VTree,
    snapshot: Snapshot,
    batch: std::vec::IntoIter<(Vec<u8>, Vec<u8>)>,
    /// Where the next batch starts; `None` after the last.
    from: Option<Vec<u8>>,
}

impl<F: Fs + Clone> OldEntries<'_, F> {
    async fn next_kept(
        &mut self,
        keep: &dyn Fn(u64) -> bool,
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        loop {
            for (k, v) in self.batch.by_ref() {
                if keep(doc_of(&k)?) {
                    return Ok(Some((k, v)));
                }
            }
            let Some(from) = self.from.take() else {
                return Ok(None);
            };
            let batch = self
                .entries
                .range_limit(self.db, &self.snapshot, &from, None, OLD_BATCH)
                .await?;
            if batch.len() == OLD_BATCH {
                if let Some((k, _)) = batch.last() {
                    let mut next = k.clone();
                    next.push(0);
                    self.from = Some(next);
                }
            }
            self.batch = batch.into_iter();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use urdr_xdm::{NodeKey, NodeKind, TreeSource};

    use super::*;
    use crate::path::{NameTest, NodeTest, StepAxis};

    #[test]
    fn whole_values_only_when_nothing_was_cut() {
        assert_eq!(
            whole_value(b"vsemir", HAS_EXACT, "všemír".as_bytes()),
            Some("všemír")
        );
        assert_eq!(whole_value(b"auto", 0, b""), Some("auto"));
        assert_eq!(whole_value(b"long", TRUNCATED, b""), None);
        assert_eq!(
            whole_value(b"long", HAS_EXACT | EXACT_TRUNCATED, b"Long"),
            None
        );
        assert_eq!(whole_value(b"x", HAS_EXACT, &[0xFF]), None);
    }

    #[test]
    fn cut_values_give_their_start() {
        assert_eq!(value_start(b"auto", 0, b""), None);
        assert_eq!(value_start(b"long", TRUNCATED, b""), Some("long"));
        assert_eq!(
            value_start(b"cert a", HAS_EXACT | EXACT_TRUNCATED, "Čert a".as_bytes()),
            Some("Čert a")
        );
        // A start cut inside a character keeps the whole ones before it.
        let cut = &"ač".as_bytes()[..2];
        assert_eq!(
            value_start(b"ac", HAS_EXACT | EXACT_TRUNCATED, cut),
            Some("a")
        );
        assert_eq!(value_start(b"x", HAS_EXACT, "ž".as_bytes()), None);
    }

    #[test]
    fn keys_sort_like_values_and_split_back() {
        let l = OrdPath::from_ordinals(&[1, 3]);
        let key = |v: &[u8], doc: u64| {
            let mut k = entry_head(VALUE_ENTRY, 1, v, doc);
            k.extend_from_slice(l.as_bytes());
            k
        };
        let a = key(b"ab", 7);
        let b = key(b"ab\0c", 7);
        let c = key(b"abc", 7);
        assert!(a < b && b < c);
        let split = |k: &[u8]| {
            let (v, d, rest) = split_key(k).unwrap();
            (v.into_owned(), d, rest.to_vec())
        };
        assert_eq!(split(&b), (b"ab\0c".to_vec(), 7, l.as_bytes().to_vec()));
        assert_eq!(split(&a), (b"ab".to_vec(), 7, l.as_bytes().to_vec()));
        for v in [&b"\0ab"[..], b"ab\0", b"\0", b"\0\0x\0", b""] {
            assert_eq!(split(&key(v, 7)), (v.to_vec(), 7, l.as_bytes().to_vec()));
        }
        // A value without a zero byte is not copied.
        assert!(matches!(split_key(&a).unwrap().0, Cow::Borrowed(b"ab")));
        // Document IDs sort like numbers.
        let docs = [0, 1, 255, 256, 70_000, u64::MAX];
        let keys: Vec<_> = docs.iter().map(|&d| key(b"ab", d)).collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        for (k, d) in keys.iter().zip(docs) {
            assert_eq!(split_key(k).unwrap().1, d);
        }
        let mut m = marker_head(1, 7);
        m.extend_from_slice(l.as_bytes());
        let (d, rest) = take_doc(&m[5..]).unwrap();
        assert_eq!((d, rest), (7, l.as_bytes()));
        assert!(take_doc(&[9, 1]).is_err());
        assert!(take_doc(&[2, 1]).is_err());
    }

    #[test]
    fn lists_round_trip_and_reject_damage() {
        let labels: Vec<OrdPath> = (1..400i64)
            .map(|n| OrdPath::from_ordinals(&[1, 2 * n + 1, 5]))
            .collect();
        let first = labels[0].as_bytes();
        // Values: every third node has an exact form.
        let mut v = Vec::new();
        let mut prev = first;
        let mut want = Vec::new();
        for (i, l) in labels.iter().enumerate() {
            if i > 0 {
                put_label(prev, l.as_bytes(), &mut v);
            }
            prev = l.as_bytes();
            if i % 3 == 0 {
                v.push(HAS_EXACT);
                put_varint(2, &mut v);
                v.extend_from_slice(b"Ab");
                want.push((l.clone(), HAS_EXACT, &b"Ab"[..]));
            } else {
                v.push(0);
                want.push((l.clone(), 0, &b""[..]));
            }
        }
        assert_eq!(nodes_of(first, &v, false).unwrap(), want);
        assert!(nodes_of(first, &v[..v.len() - 1], false).is_err());
        assert!(nodes_of(first, &[], false).is_err());
        // Markers hold labels only.
        let mut m = Vec::new();
        put_label(first, labels[1].as_bytes(), &mut m);
        let got = nodes_of(first, &m, true).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].0, labels[1]);
        assert_eq!(nodes_of(first, &[], true).unwrap().len(), 1);
    }

    #[test]
    fn entries_decide_exact_and_prefix_tests() {
        // `Všemír`, stored under `vsemir` with its exact value.
        let e = "Všemír".as_bytes();
        let k = b"vsemir";
        let d = |t, k: &[u8], f, e| decide(t, k, f, e);
        assert_eq!(d(Test::ExactEq("Všemír"), k, HAS_EXACT, e), Some(true));
        assert_eq!(d(Test::ExactEq("všemír"), k, HAS_EXACT, e), None);
        assert_eq!(d(Test::ExactPrefix("Vše"), k, HAS_EXACT, e), Some(true));
        assert_eq!(d(Test::ExactPrefix("vše"), k, HAS_EXACT, e), None);
        assert_eq!(d(Test::ExactPrefix("Všemírx"), k, HAS_EXACT, e), None);
        assert_eq!(
            d(Test::FoldedEq { long: false }, k, HAS_EXACT, e),
            Some(true)
        );
        // `vsemir` is its own fold: the key is the exact value.
        assert_eq!(d(Test::ExactEq("vsemir"), k, 0, b""), Some(true));
        // A value longer than the key: only a long query can match, and
        // only as a candidate.
        let long = "a".repeat(MAX_KEY_VALUE);
        let query = "a".repeat(MAX_KEY_VALUE + 5);
        let l = long.as_bytes();
        assert_eq!(d(Test::ExactEq(&query), l, TRUNCATED, b""), Some(false));
        assert_eq!(d(Test::ExactEq(&long), l, TRUNCATED, b""), None);
        assert_eq!(d(Test::ExactPrefix("aaa"), l, TRUNCATED, b""), Some(true));
        assert_eq!(d(Test::ExactPrefix(&query), l, TRUNCATED, b""), Some(false));
    }

    fn is_wrapper(doc: &StoredDocument, node: NodeKey) -> bool {
        if doc.kind(node) != NodeKind::Element {
            return false;
        }
        let mut has_element = false;
        let mut child = doc.first_child(node);
        while let Some(c) = child {
            match doc.kind(c) {
                NodeKind::Element => has_element = true,
                NodeKind::Text => {
                    let text = doc.string_value(c);
                    if !text
                        .bytes()
                        .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
                    {
                        return false;
                    }
                }
                _ => {}
            }
            child = doc.next_sibling(c);
        }
        has_element
    }

    /// [`entries_of`] node by node, through the document's navigation:
    /// what the one pass must give.
    async fn entries_node_by_node(
        paths: &PathIndex<urdr_sim::SimFs>,
        doc: &StoredDocument,
    ) -> Vec<(Vec<u8>, OrdPath, Vec<u8>)> {
        let mut nodes = Vec::new();
        for (path, label) in paths.postings_of(doc).await.unwrap() {
            let node = doc.find(&label).unwrap();
            if is_wrapper(doc, node) {
                nodes.push((marker_head(path, doc.doc_id()), label, Vec::new()));
            } else {
                let value = doc.string_value(node);
                nodes.push(value_entry(path, doc.doc_id(), label, &value));
            }
        }
        nodes.sort();
        nodes
    }

    /// A document stored a batch at a time ([`ValueEntries`]) gets the
    /// entries [`entries_of`] gives the whole document, whatever the
    /// batch size, also when entries and text spill to files.
    #[test]
    fn a_document_stored_in_batches_gets_the_same_value_entries() {
        use urdr_nodestore::{NodeStore, StreamParser};
        let mut long = String::from("<r><a>");
        for i in 0..3000 {
            long.push_str(&format!("Všemír {i} ČH ch čh <b>x</b> "));
        }
        long.push_str("</a><w>\n  <v>1</v>\n  <v>ﬁ İ</v>\n</w></r>");
        let docs = [
            fixture("haller1_0001-0017.xml"),
            fixture("Sermo_de_die_iudicii.xml"),
            long.into_bytes(),
            b"<e a='&#xC1;b'/>".to_vec(),
        ];
        let sim = urdr_sim::Sim::new(13);
        let fs = sim.fs();
        let config = urdr_txn::DbConfig {
            buffer: urdr_bufmgr::BufferConfig {
                capacity: 256,
                max_pages: 1 << 16,
            },
            wal: urdr_wal::WalConfig {
                segment_size: 4 * 1024 * 1024,
            },
        };
        sim.handle()
            .block_on(async {
                let db = Database::create(
                    &fs,
                    std::path::Path::new("/db"),
                    *b"value-batches!!!",
                    config,
                )
                .await
                .unwrap();
                let store = NodeStore::open(&db).await.unwrap();
                let paths = PathIndex::open(&db).await.unwrap();
                let values = ValueIndex::open(&db).await.unwrap();
                let mut next = 1u64;
                for (n, xml) in docs.iter().enumerate() {
                    let txn = db.begin().await.unwrap();
                    let whole = next;
                    next += 1;
                    let (_, doc) = store.store_xml_doc(&txn, whole, xml).await.unwrap();
                    let want = entries_of(&paths, &doc).await.unwrap();
                    for (batch, text) in [(1, 8192), (7, 1 << 20), (500, 8192), (1 << 20, 1 << 20)]
                    {
                        let id = next;
                        next += 1;
                        let mut parser = StreamParser::new(xml).unwrap();
                        let mut w = store.write_doc(&txn, id).await.unwrap();
                        let mut p = paths.entries(whole, 4096).await.unwrap();
                        let mut v = values.entries_with_text(whole, 4096, text).await.unwrap();
                        while let Some(b) = parser.next_batch(batch).unwrap() {
                            let records = w.write(b).await.unwrap();
                            let postings = p.push(&paths, &records, w.names()).await.unwrap();
                            v.push(&records, postings).await.unwrap();
                        }
                        w.finish().await.unwrap();
                        let mut got = Vec::new();
                        v.each(async |k, val| {
                            got.push((k, val));
                            Ok(())
                        })
                        .await
                        .unwrap();
                        assert_eq!(got, want, "document {n}, batches of {batch}, text {text}");
                    }
                    txn.commit().await.unwrap();
                }
            })
            .unwrap();
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../testdata/fixtures")
                .join(name),
        )
        .unwrap()
    }

    /// Stores `docs` and checks that [`entries_of`] gives each the
    /// entries [`entries_node_by_node`] does, grouped the same way.
    fn check_entries(docs: &[Vec<u8>]) {
        let sim = urdr_sim::Sim::new(3);
        let fs = sim.fs();
        let config = urdr_txn::DbConfig {
            buffer: urdr_bufmgr::BufferConfig {
                capacity: 256,
                max_pages: 1 << 16,
            },
            wal: urdr_wal::WalConfig {
                segment_size: 4 * 1024 * 1024,
            },
        };
        sim.handle()
            .block_on(async {
                let path = std::path::Path::new("/db");
                let db = Database::create(&fs, path, *b"value-one-pass!!", config)
                    .await
                    .unwrap();
                let store = urdr_nodestore::NodeStore::open(&db).await.unwrap();
                let paths = PathIndex::open(&db).await.unwrap();
                let txn = db.begin().await.unwrap();
                for (i, x) in docs.iter().enumerate() {
                    store.store_xml(&txn, i as u64 + 1, x).await.unwrap();
                }
                txn.commit().await.unwrap();
                let snap = db.snapshot();
                for i in 1..=docs.len() as u64 {
                    let doc = store.read(&snap, i).await.unwrap().unwrap();
                    let want = entries_node_by_node(&paths, &doc).await;
                    assert!(!want.is_empty());
                    // The same nodes, grouped into lists: compare the
                    // labels and bytes each key's list holds.
                    let got = entries_of(&paths, &doc).await.unwrap();
                    let mut flat = Vec::new();
                    for (key, list) in &got {
                        assert!(list.len() <= VTree::max_value(key.len()), "document {i}");
                        let marker = key[4] == WRAPPER_MARKER;
                        let (head, first) = if marker {
                            let (_, rest) = take_doc(&key[5..]).unwrap();
                            (key[..key.len() - rest.len()].to_vec(), rest)
                        } else {
                            let (_, _, rest) = split_key(key).unwrap();
                            (key[..key.len() - rest.len()].to_vec(), rest)
                        };
                        for (label, flags, exact) in nodes_of(first, list, marker).unwrap() {
                            let mut entry = Vec::new();
                            if !marker {
                                entry.push(flags);
                                if flags & HAS_EXACT != 0 {
                                    put_varint(exact.len(), &mut entry);
                                    entry.extend_from_slice(exact);
                                }
                            }
                            flat.push((head.clone(), label, entry));
                        }
                    }
                    assert_eq!(flat, want, "document {i}");
                    // The table finds the same paths, on any thread.
                    let table = paths.table();
                    let shared = std::sync::Arc::new(doc);
                    let doc2 = std::sync::Arc::clone(&shared);
                    let (postings, entries) = std::thread::spawn(move || {
                        let postings = table.postings_of(&doc2).unwrap();
                        let entries = entries_with(&doc2, postings.clone()).unwrap();
                        (postings, entries)
                    })
                    .join()
                    .unwrap();
                    assert_eq!(postings, paths.postings_of(&shared).await.unwrap());
                    assert_eq!(entries, got, "document {i}");
                }
            })
            .unwrap();
    }

    /// A table taken before a path was first used does not know it, and
    /// says so instead of giving a wrong path.
    #[test]
    fn a_path_missing_from_the_table_is_an_error() {
        let sim = urdr_sim::Sim::new(4);
        let fs = sim.fs();
        sim.handle()
            .block_on(async {
                let db = Database::create(
                    &fs,
                    std::path::Path::new("/db"),
                    *b"value-path-table",
                    rebuild_config(256),
                )
                .await
                .unwrap();
                let store = urdr_nodestore::NodeStore::open(&db).await.unwrap();
                let paths = PathIndex::open(&db).await.unwrap();
                let txn = db.begin().await.unwrap();
                let (_, first) = store.store_xml_doc(&txn, 1, b"<r><a/></r>").await.unwrap();
                paths.add(&txn, &first).await.unwrap();
                let before = paths.table();
                let (_, second) = store
                    .store_xml_doc(&txn, 2, b"<r><a/><b/></r>")
                    .await
                    .unwrap();
                paths.add(&txn, &second).await.unwrap();
                txn.commit().await.unwrap();
                assert!(before.postings_of(&first).is_ok());
                assert!(matches!(
                    before.postings_of(&second),
                    Err(IndexError::Corrupt(_))
                ));
                let after = paths.table();
                assert_eq!(after.len(), before.len() + 1);
                assert_eq!(
                    after.postings_of(&second).unwrap(),
                    paths.postings_of(&second).await.unwrap()
                );
            })
            .unwrap();
    }

    /// A prefix lookup that stops after its first batch still hands over
    /// every value filed apart, every entry that leaves the last key read
    /// for a byte the bound does not order, and the wrapper markers; it
    /// skips the rest.
    #[test]
    fn a_lookup_that_stops_reads_only_what_can_still_sort_first() {
        let sim = urdr_sim::Sim::new(3);
        let fs = sim.fs();
        sim.handle()
            .block_on(async {
                let db = Database::create(
                    &fs,
                    std::path::Path::new("/db"),
                    *b"value-stop-early",
                    rebuild_config(64),
                )
                .await
                .unwrap();
                let store = urdr_nodestore::NodeStore::open(&db).await.unwrap();
                let paths = PathIndex::open(&db).await.unwrap();
                let values = ValueIndex::open(&db).await.unwrap();
                // A first batch of `ca00` to `ca63`, then more of them;
                // values that leave `ca63` for a byte the bound does not
                // order (`c{`, `cа` in Cyrillic, `ca;`, `ca6_`); values
                // filed apart (`cͣ`, `čh`); and a wrapper. Values after
                // `ca63` that only add to it or leave it for a byte the
                // bound orders are skipped.
                let plain: Vec<String> = (0..100).map(|i| format!("ca{i:02}")).collect();
                let tails = ["c{", "c\u{430}", "ca;", "ca6_"];
                let apart = ["c\u{363}z", "\u{10D}hata"];
                let skipped = ["ca64", "cb", "ca7", "ca63 x", "ca63,", "ca6a", "cz"];
                let mut xml = String::from("<r>");
                for v in plain
                    .iter()
                    .map(String::as_str)
                    .chain(tails)
                    .chain(apart)
                    .chain(skipped)
                {
                    xml.push_str(&format!("<w>{v}</w>"));
                }
                xml.push_str("<w><x/></w></r>");
                let txn = db.begin().await.unwrap();
                let (_, doc) = store.store_xml_doc(&txn, 1, xml.as_bytes()).await.unwrap();
                paths.add(&txn, &doc).await.unwrap();
                values.add(&txn, &paths, &doc).await.unwrap();
                txn.commit().await.unwrap();
                let s = db.snapshot();
                let w = paths.match_paths(&[Step {
                    axis: StepAxis::Descendant,
                    kind: NodeTest::Element,
                    name: NameTest::local("w"),
                }]);
                let mut asked = Vec::new();
                let mut got = Vec::new();
                values
                    .starts_with_until(
                        &s,
                        &w,
                        "c",
                        KeyForm::Folded,
                        None,
                        |h, v| got.push((h.certain, v.whole().map(str::to_owned))),
                        |key, fixed| {
                            asked.push((String::from_utf8(key.to_vec()).unwrap(), fixed));
                            true
                        },
                    )
                    .await
                    .unwrap();
                assert_eq!(asked, [("ca63".to_owned(), 1)]);
                let mut want: Vec<(bool, Option<String>)> = plain[..64]
                    .iter()
                    .map(String::as_str)
                    .chain(tails)
                    .chain(apart)
                    .map(|v| (true, Some(v.to_owned())))
                    .collect();
                want.push((false, None));
                got.sort();
                want.sort();
                assert_eq!(got, want);
                // Without stopping, every value.
                let all = values
                    .starts_with(&s, &w, "c", KeyForm::Folded, None)
                    .await
                    .unwrap();
                assert_eq!(
                    all.len(),
                    plain.len() + tails.len() + apart.len() + skipped.len() + 1
                );
                // Values filed apart are found by every lookup (besides
                // the wrapper, which every lookup gives as a candidate).
                // `cͣz` folds to `cz`, as the plain `cz` does.
                for (v, folded) in apart.into_iter().zip([2, 1]) {
                    for (form, want) in [(KeyForm::Exact, 1), (KeyForm::Folded, folded)] {
                        let hits = values.eq(&s, &w, v, form, None).await.unwrap();
                        let certain = hits.iter().filter(|h| h.certain).count();
                        assert_eq!((certain, hits.len()), (want, want + 1), "{v}");
                    }
                }
            })
            .unwrap();
    }

    fn rebuild_config(capacity: usize) -> urdr_txn::DbConfig {
        urdr_txn::DbConfig {
            buffer: urdr_bufmgr::BufferConfig {
                capacity,
                max_pages: 1 << 16,
            },
            wal: urdr_wal::WalConfig {
                segment_size: 4 * 1024 * 1024,
            },
        }
    }

    /// The trace of every disk operation of storing `docs` documents and
    /// rebuilding the value index over them on `threads` threads, with a
    /// small page cache and sort memory, so pages and sort runs reach the
    /// disk during the rebuild; and what lookups of a few values find.
    fn rebuild_trace(docs: u64, threads: usize) -> (u64, Vec<Vec<ValueHit>>) {
        let sim = urdr_sim::Sim::new(9);
        let fs = sim.fs();
        let handle = sim.handle();
        let found = handle
            .block_on(async {
                let db = Database::create(
                    &fs,
                    std::path::Path::new("/db"),
                    *b"value-rebuild-th",
                    rebuild_config(24),
                )
                .await
                .unwrap();
                let store = urdr_nodestore::NodeStore::open(&db).await.unwrap();
                let paths = PathIndex::open(&db).await.unwrap();
                let values = ValueIndex::open(&db).await.unwrap();
                let txn = db.begin().await.unwrap();
                for id in 1..=docs {
                    let mut xml = String::from("<r>");
                    for i in 0..40 {
                        let v = (id * 7 + i * 13) % 50;
                        xml.push_str(&format!("<e n='{i}'><w>slovo{v}</w><x>Věc {v}</x></e>"));
                    }
                    xml.push_str("</r>");
                    let (_, doc) = store.store_xml_doc(&txn, id, xml.as_bytes()).await.unwrap();
                    paths.add(&txn, &doc).await.unwrap();
                }
                txn.commit().await.unwrap();
                let mut rebuild = values.rebuild(4096).await.unwrap().threads(threads);
                let s = rebuild.snapshot().unwrap().clone();
                for id in 1..=docs {
                    let doc = store.read(&s, id).await.unwrap().unwrap();
                    rebuild.add(&paths, doc).await.unwrap();
                }
                rebuild.finish().await.unwrap();
                drop(rebuild);
                let s = db.snapshot();
                let mut found = Vec::new();
                for (name, kind, v) in [
                    ("w", NodeTest::Element, "slovo3"),
                    ("x", NodeTest::Element, "vec 7"),
                    ("n", NodeTest::Attribute, "12"),
                ] {
                    let ids = paths.match_paths(&[Step {
                        axis: StepAxis::Descendant,
                        kind,
                        name: NameTest::local(name),
                    }]);
                    found.push(values.eq(&s, &ids, v, KeyForm::Folded, None).await.unwrap());
                }
                found
            })
            .unwrap();
        (handle.trace_hash(), found)
    }

    /// However many threads a rebuild uses, it reads and writes the same
    /// storage in the same order, so it builds the same index and a
    /// simulated run replays exactly.
    #[test]
    fn a_rebuild_does_the_same_disk_operations_on_any_number_of_threads() {
        let (trace, found) = rebuild_trace(60, 1);
        assert!(found.iter().all(|hits| !hits.is_empty()));
        for threads in [2, 4, 8] {
            assert_eq!(
                rebuild_trace(60, threads),
                (trace, found.clone()),
                "{threads} threads"
            );
        }
    }

    #[test]
    fn one_pass_gives_the_entries_of_each_node() {
        let mixed = "<r a='Á' b=''>  <w>\n <x>Vše</x> <!-- c --> <y z='1'/>\n</w>\
            <m>a<i>b</i>c<![CDATA[ d ]]></m><e/><t> </t><n><o>x</o>y</n>\
            <deep><d1><d2><d3>Hluboko</d3></d2> </d1></deep></r>";
        // Long values with capitals, kept in full beside the folded key,
        // that start the same: they share lists, which must still fit.
        let long = "Floribus et lignis ".repeat(15);
        let mut repeated = format!("<r>{}", "<d>".repeat(100));
        for i in 0..40 {
            repeated.push_str(&format!("<e a='{long}'>{long}{i}</e>"));
        }
        repeated.push_str(&"</d>".repeat(100));
        repeated.push_str("</r>");
        check_entries(&[
            fixture("haller1_0001-0017.xml"),
            fixture("Sermo_de_die_iudicii.xml"),
            mixed.as_bytes().to_vec(),
            repeated.into_bytes(),
        ]);
    }

    /// Small documents of nested elements, text and attributes.
    fn xml() -> impl proptest::strategy::Strategy<Value = String> {
        use proptest::prelude::*;
        let leaf = prop_oneof![
            "[a-zé \n]{0,4}".prop_map(|t| t),
            Just("<e/>".to_owned()),
            "[a-zÁ ]{0,3}".prop_map(|v| format!("<a v='{v}'/>")),
        ];
        leaf.prop_recursive(4, 40, 4, |inner| {
            (
                prop::sample::select(vec!["a", "b", "c"]),
                proptest::option::of("[a-z ]{0,3}"),
                prop::collection::vec(inner, 0..4),
            )
                .prop_map(|(name, attr, kids)| {
                    let attr = attr.map_or(String::new(), |v| format!(" k='{v}'"));
                    format!("<{name}{attr}>{}</{name}>", kids.concat())
                })
        })
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(16))]

        #[test]
        fn one_pass_agrees_on_any_tree(
            docs in proptest::collection::vec(xml(), 1..24)
        ) {
            let docs: Vec<Vec<u8>> =
                docs.iter().map(|d| format!("<r>{d}</r>").into_bytes()).collect();
            check_entries(&docs);
        }
    }

    #[test]
    fn cut_respects_characters() {
        let s = "é".repeat(150);
        let (v, t) = cut(&s);
        assert!(t && v.len() <= MAX_KEY_VALUE && v.len() % 2 == 0);
        assert_eq!(cut("short"), ("short", false));
    }
}
