//! The automatic path-value index (P1-14b, decisions 24, 42 and 74).
//!
//! Elements and attributes are filed under their path ID and their string
//! value, so `//lemma[. = 'všemír']` and prefix searches are one range
//! read.
//!
//! Each node has one entry, keyed by its folded value
//! ([`urdr_collation::fold`], decision 43: accents removed, case folded),
//! so `vsemir` and `VŠEMÍR` find `všemír`. When the exact value differs
//! from the folded one, the entry's value holds the exact value, and an
//! exact lookup reads the folded key and compares it. Keys and stored
//! values hold at most [`MAX_KEY_VALUE`] bytes; a lookup that only matches
//! the first bytes of a longer value reports the node as a candidate the
//! caller must re-check against the document.
//!
//! An element that only wraps other elements (its own text is whitespace,
//! such as `entry` or `form` in a dictionary) gets a marker instead of its
//! value, because its string value is all its children's text run together.
//! Every lookup on its path returns the marker as a candidate to re-check.
//!
//! The fold version and the entry layout are stored with the index, and
//! the catalog rebuilds the index when either changes.

use std::fmt;

use urdr_collation::{FOLD_VERSION, fold, fold_prefix};
use urdr_io::Fs;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::{Database, Snapshot, Txn, VTree, prefix_end};
use urdr_xdm::{NodeKey, NodeKind, TreeSource};

use crate::path::{PathId, PathIndex, Posting, Result, Step, corrupt};

/// Most bytes of a value kept in a key or an entry.
pub const MAX_KEY_VALUE: usize = 200;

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
/// Version of the entry layout: 2 is one folded entry per node and
/// wrapper markers (decision 74).
const LAYOUT_VERSION: u32 = 2;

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

fn value_prefix(path: PathId, v: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(8 + v.len());
    k.extend_from_slice(&path.to_be_bytes());
    k.push(VALUE_ENTRY);
    put_escaped(&mut k, v);
    k
}

fn entry_key(path: PathId, v: &[u8], doc: u64, label: &OrdPath) -> Vec<u8> {
    let mut k = value_prefix(path, v);
    k.extend_from_slice(&[0, 0]);
    k.extend_from_slice(&doc.to_be_bytes());
    k.extend_from_slice(label.as_bytes());
    k
}

fn marker_prefix(path: PathId) -> Vec<u8> {
    let mut k = Vec::with_capacity(16);
    k.extend_from_slice(&path.to_be_bytes());
    k.push(WRAPPER_MARKER);
    k
}

fn marker_key(path: PathId, doc: u64, label: &OrdPath) -> Vec<u8> {
    let mut k = marker_prefix(path);
    k.extend_from_slice(&doc.to_be_bytes());
    k.extend_from_slice(label.as_bytes());
    k
}

fn doc_and_label(rest: &[u8]) -> Result<(u64, OrdPath)> {
    if rest.len() < 8 {
        return Err(corrupt("short value index key"));
    }
    let mut d = [0u8; 8];
    d.copy_from_slice(&rest[..8]);
    let label = OrdPath::from_bytes(&rest[8..])
        .map_err(|e| corrupt(format!("bad label in value index: {e}")))?;
    Ok((u64::from_be_bytes(d), label))
}

/// Splits an entry key after the path: (folded value, document, label).
fn split_key(k: &[u8]) -> Result<(Vec<u8>, u64, OrdPath)> {
    let mut value = Vec::new();
    let mut i = 5;
    while i + 1 < k.len() {
        if k[i] == 0 {
            if k[i + 1] == 0 {
                let (doc, label) = doc_and_label(&k[i + 2..])?;
                return Ok((value, doc, label));
            }
            value.push(0);
            i += 2;
        } else {
            value.push(k[i]);
            i += 1;
        }
    }
    Err(corrupt("value index key has no terminator"))
}

/// Whether `node` only wraps other elements: it has an element child, and
/// every text child is whitespace.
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

/// What one entry says about a test: no match, a certain match, or a
/// candidate the caller must re-check.
fn decide(test: Test<'_>, folded_key: &[u8], v: &[u8]) -> Result<Option<bool>> {
    let flags = v.first().copied().unwrap_or(0);
    let truncated = flags & TRUNCATED != 0;
    // The exact value as stored, and whether it was cut.
    let (exact, exact_cut) = if flags & HAS_EXACT != 0 {
        (&v[1..], flags & EXACT_TRUNCATED != 0)
    } else {
        (folded_key, truncated)
    };
    Ok(match test {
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
    })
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
    /// database, a new fold or an older layout), the caller rebuilds:
    /// [`clear`](Self::clear), [`add`](Self::add) every indexed document,
    /// then [`mark_current`](Self::mark_current), all in one transaction.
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

    async fn entries_of(
        &self,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut out = Vec::new();
        let id = doc.doc_id();
        for (path, label) in paths.postings_of(doc).await? {
            let node = doc
                .find(&label)
                .ok_or_else(|| corrupt(format!("node {label} vanished")))?;
            if is_wrapper(doc, node) {
                out.push((marker_key(path, id, &label), Vec::new()));
                continue;
            }
            let value = doc.string_value(node);
            let folded = fold(&value);
            let (f, truncated) = cut(&folded);
            let mut entry = vec![if truncated { TRUNCATED } else { 0 }];
            if value != folded {
                let (v, exact_cut) = cut(&value);
                entry[0] |= HAS_EXACT;
                if exact_cut {
                    entry[0] |= EXACT_TRUNCATED;
                }
                entry.extend_from_slice(v.as_bytes());
            }
            out.push((entry_key(path, f.as_bytes(), id, &label), entry));
        }
        out.sort();
        Ok(out)
    }

    /// Indexes the values of every element and attribute of `doc` in `txn`.
    pub async fn add(
        &self,
        txn: &Txn<F>,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<()> {
        for (k, v) in self.entries_of(paths, doc).await? {
            self.entries.put(txn, &k, &v).await?;
        }
        Ok(())
    }

    /// Removes the entries of `doc` in `txn`. Entries that are not there
    /// (the collection had the index turned off) are skipped.
    pub async fn remove(
        &self,
        txn: &Txn<F>,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<()> {
        for (k, _) in self.entries_of(paths, doc).await? {
            self.entries.delete(txn, &k).await?;
        }
        Ok(())
    }

    /// Reads the entries of `path` whose folded key starts with `key`
    /// (followed by the terminator when `whole`), keeps those `test`
    /// accepts, and adds every wrapper marker on `path` as a candidate.
    async fn lookup(
        &self,
        snapshot: &Snapshot,
        path: PathId,
        key: &str,
        whole: bool,
        test: Test<'_>,
        doc: Option<u64>,
    ) -> Result<Vec<ValueHit>> {
        let mut out = Vec::new();
        let mut from = value_prefix(path, key.as_bytes());
        if whole {
            from.extend_from_slice(&[0, 0]);
        }
        let to = prefix_end(&from);
        for (k, v) in self
            .entries
            .range(&self.db, snapshot, &from, to.as_deref())
            .await?
        {
            let (folded, d, label) = split_key(&k)?;
            if doc.is_some_and(|x| x != d) {
                continue;
            }
            if let Some(certain) = decide(test, &folded, &v)? {
                out.push(ValueHit {
                    posting: Posting { doc: d, label },
                    certain,
                });
            }
        }
        let mut from = marker_prefix(path);
        if let Some(d) = doc {
            from.extend_from_slice(&d.to_be_bytes());
        }
        let to = prefix_end(&from);
        for (k, _) in self
            .entries
            .range(&self.db, snapshot, &from, to.as_deref())
            .await?
        {
            let (d, label) = doc_and_label(&k[5..])?;
            out.push(ValueHit {
                posting: Posting { doc: d, label },
                certain: false,
            });
        }
        Ok(out)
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
        let folded = fold(value);
        let (key, long) = cut(&folded);
        let test = match form {
            KeyForm::Exact => Test::ExactEq(value),
            KeyForm::Folded => Test::FoldedEq { long },
        };
        let mut out = Vec::new();
        for &p in paths {
            // A folded value of 200 bytes or less only matches whole keys;
            // a longer one only cut keys, which the test sorts out.
            out.extend(self.lookup(snapshot, p, key, true, test, doc).await?);
        }
        out.sort();
        Ok(out)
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
        let folded = match form {
            KeyForm::Exact => fold_prefix(prefix),
            KeyForm::Folded => fold(prefix),
        };
        let (key, long) = cut(&folded);
        let test = match form {
            KeyForm::Exact => Test::ExactPrefix(prefix),
            KeyForm::Folded => Test::FoldedPrefix { long },
        };
        let mut out = Vec::new();
        for &p in paths {
            out.extend(self.lookup(snapshot, p, key, false, test, doc).await?);
        }
        out.sort();
        Ok(out)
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn keys_sort_like_values_and_split_back() {
        let l = OrdPath::from_ordinals(&[1, 3]);
        let a = entry_key(1, b"ab", 7, &l);
        let b = entry_key(1, b"ab\0c", 7, &l);
        let c = entry_key(1, b"abc", 7, &l);
        assert!(a < b && b < c);
        assert_eq!(split_key(&b).unwrap(), (b"ab\0c".to_vec(), 7, l.clone()));
        assert_eq!(split_key(&a).unwrap(), (b"ab".to_vec(), 7, l.clone()));
        let m = marker_key(1, 7, &l);
        assert_eq!(doc_and_label(&m[5..]).unwrap(), (7, l));
    }

    #[test]
    fn entries_decide_exact_and_prefix_tests() {
        // `Všemír`, stored under `vsemir` with its exact value.
        let mut e = vec![HAS_EXACT];
        e.extend_from_slice("Všemír".as_bytes());
        let k = b"vsemir";
        assert_eq!(decide(Test::ExactEq("Všemír"), k, &e).unwrap(), Some(true));
        assert_eq!(decide(Test::ExactEq("všemír"), k, &e).unwrap(), None);
        assert_eq!(decide(Test::ExactPrefix("Vše"), k, &e).unwrap(), Some(true));
        assert_eq!(decide(Test::ExactPrefix("vše"), k, &e).unwrap(), None);
        assert_eq!(decide(Test::ExactPrefix("Všemírx"), k, &e).unwrap(), None);
        assert_eq!(
            decide(Test::FoldedEq { long: false }, k, &e).unwrap(),
            Some(true)
        );
        // `vsemir` is its own fold: the key is the exact value.
        assert_eq!(
            decide(Test::ExactEq("vsemir"), k, &[0]).unwrap(),
            Some(true)
        );
        // A value longer than the key: only a long query can match, and
        // only as a candidate.
        let long = "a".repeat(MAX_KEY_VALUE);
        let query = "a".repeat(MAX_KEY_VALUE + 5);
        let t = [TRUNCATED];
        assert_eq!(
            decide(Test::ExactEq(&query), long.as_bytes(), &t).unwrap(),
            Some(false)
        );
        assert_eq!(
            decide(Test::ExactEq(&long), long.as_bytes(), &t).unwrap(),
            None
        );
        assert_eq!(
            decide(Test::ExactPrefix("aaa"), long.as_bytes(), &t).unwrap(),
            Some(true)
        );
        assert_eq!(
            decide(Test::ExactPrefix(&query), long.as_bytes(), &t).unwrap(),
            Some(false)
        );
    }

    #[test]
    fn cut_respects_characters() {
        let s = "é".repeat(150);
        let (v, t) = cut(&s);
        assert!(t && v.len() <= MAX_KEY_VALUE && v.len() % 2 == 0);
        assert_eq!(cut("short"), ("short", false));
    }
}
