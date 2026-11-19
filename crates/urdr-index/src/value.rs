//! The automatic path-value index (P1-14b, decision 24).
//!
//! Every element and attribute is filed under its path ID and its string
//! value, so `//lemma[. = 'všemír']` and prefix searches are one range
//! read. Keys hold at most [`MAX_KEY_VALUE`] bytes of the value; an entry
//! whose value was longer is marked, and a lookup that reaches it reports
//! it as a candidate the caller must re-check against the document.
//!
//! Beside the exact value, each node is findable by its folded value
//! ([`urdr_collation::fold`], decision 43: accents removed, case folded),
//! so `vsemir` finds `všemír`. A node whose value is already its own fold
//! has no second entry; its exact entry is marked and serves both forms.
//! The fold version is stored with the index, and the catalog rebuilds the
//! index when it changes.

use std::fmt;

use urdr_collation::{FOLD_VERSION, fold};
use urdr_io::Fs;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::{Database, Snapshot, Txn, VTree, prefix_end};
use urdr_xdm::TreeSource;

use crate::path::{PathId, PathIndex, Posting, Result, Step, corrupt};

/// Most bytes of a value kept in a key.
pub const MAX_KEY_VALUE: usize = 200;

/// Which form of the value a key holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyForm {
    /// The string value as stored.
    Exact,
    /// The value folded by [`urdr_collation::fold`]: accents removed and
    /// case folded. Lookups fold their input the same way.
    Folded,
}

impl KeyForm {
    fn byte(self) -> u8 {
        match self {
            Self::Exact => 0,
            Self::Folded => 1,
        }
    }
}

/// Entry value flag: the key holds only the first [`MAX_KEY_VALUE`] bytes.
const TRUNCATED: u8 = 1;
/// Entry value flag (exact entries only): the value is its own fold, so
/// the exact entry also answers folded lookups.
const SELF_FOLDED: u8 = 2;

/// Key in the meta tree holding the fold version the entries were built
/// with.
const FOLD_VERSION_KEY: &[u8] = b"fold-version";

/// One node found by a value lookup.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ValueHit {
    /// The node.
    pub posting: Posting,
    /// `true` when the key held the whole value, so the match is certain;
    /// `false` when the value was longer than the key and the caller must
    /// compare it in the document.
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

fn value_prefix(path: PathId, form: KeyForm, v: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(8 + v.len());
    k.extend_from_slice(&path.to_be_bytes());
    k.push(form.byte());
    put_escaped(&mut k, v);
    k
}

fn entry_key(path: PathId, form: KeyForm, v: &[u8], doc: u64, label: &OrdPath) -> Vec<u8> {
    let mut k = value_prefix(path, form, v);
    k.extend_from_slice(&[0, 0]);
    k.extend_from_slice(&doc.to_be_bytes());
    k.extend_from_slice(label.as_bytes());
    k
}

/// Splits a key after the value terminator: (document, label).
fn tail(k: &[u8]) -> Result<(u64, OrdPath)> {
    let mut i = 5;
    while i + 1 < k.len() {
        if k[i] == 0 {
            if k[i + 1] == 0 {
                let rest = &k[i + 2..];
                if rest.len() < 8 {
                    return Err(corrupt("short value index key"));
                }
                let mut d = [0u8; 8];
                d.copy_from_slice(&rest[..8]);
                let label = OrdPath::from_bytes(&rest[8..])
                    .map_err(|e| corrupt(format!("bad label in value index: {e}")))?;
                return Ok((u64::from_be_bytes(d), label));
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    Err(corrupt("value index key has no terminator"))
}

/// Which entries a range read keeps.
#[derive(Clone, Copy)]
struct Filter {
    /// Only this document.
    doc: Option<u64>,
    /// `Some(true)`: only entries holding the whole value; `Some(false)`:
    /// only truncated ones.
    require_full: Option<bool>,
    /// Only exact entries whose value is its own fold.
    require_self_folded: bool,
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
    /// current [`FOLD_VERSION`]. When not (a new database, or a new fold),
    /// the caller rebuilds: [`clear`](Self::clear), [`add`](Self::add)
    /// every indexed document, then [`mark_current`](Self::mark_current),
    /// all in one transaction.
    pub async fn is_current(&self, snapshot: &Snapshot) -> Result<bool> {
        let v = self.meta.get(&self.db, snapshot, FOLD_VERSION_KEY).await?;
        Ok(v.as_deref() == Some(&FOLD_VERSION.to_le_bytes()[..]))
    }

    /// Records in `txn` that the entries match the current fold version.
    pub async fn mark_current(&self, txn: &Txn<F>) -> Result<()> {
        self.meta
            .put(txn, FOLD_VERSION_KEY, &FOLD_VERSION.to_le_bytes())
            .await?;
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
    ) -> Result<Vec<(Vec<u8>, u8)>> {
        let mut out = Vec::new();
        let id = doc.doc_id();
        for (path, label) in paths.postings_of(doc).await? {
            let node = doc
                .find(&label)
                .ok_or_else(|| corrupt(format!("node {label} vanished")))?;
            let value = doc.string_value(node);
            let folded = fold(&value);
            let (v, truncated) = cut(&value);
            let mut flags = if truncated { TRUNCATED } else { 0 };
            if folded == value {
                flags |= SELF_FOLDED;
            } else {
                let (f, truncated) = cut(&folded);
                out.push((
                    entry_key(path, KeyForm::Folded, f.as_bytes(), id, &label),
                    if truncated { TRUNCATED } else { 0 },
                ));
            }
            out.push((
                entry_key(path, KeyForm::Exact, v.as_bytes(), id, &label),
                flags,
            ));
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
        for (k, flags) in self.entries_of(paths, doc).await? {
            self.entries.put(txn, &k, &[flags]).await?;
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

    async fn scan(
        &self,
        snapshot: &Snapshot,
        from: &[u8],
        to: Option<&[u8]>,
        out: &mut Vec<ValueHit>,
        filter: Filter,
    ) -> Result<()> {
        let Filter {
            doc,
            require_full,
            require_self_folded,
        } = filter;
        for (k, v) in self.entries.range(&self.db, snapshot, from, to).await? {
            let flags = v.first().copied().unwrap_or(0);
            let truncated = flags & TRUNCATED != 0;
            if require_full.is_some_and(|full| full == truncated) {
                continue;
            }
            if require_self_folded && flags & SELF_FOLDED == 0 {
                continue;
            }
            let (d, label) = tail(&k)?;
            if doc.is_some_and(|x| x != d) {
                continue;
            }
            out.push(ValueHit {
                posting: Posting { doc: d, label },
                certain: !truncated,
            });
        }
        Ok(())
    }

    /// The key forms to read for a lookup in `form`, with whether hits
    /// must be self-folded exact entries.
    fn forms(form: KeyForm) -> &'static [(KeyForm, bool)] {
        match form {
            KeyForm::Exact => &[(KeyForm::Exact, false)],
            KeyForm::Folded => &[(KeyForm::Folded, false), (KeyForm::Exact, true)],
        }
    }

    /// Nodes on `paths` whose string value equals `value`, sorted by
    /// document and document order. With [`KeyForm::Folded`], `value` is
    /// folded and compared with the folded node values.
    pub async fn eq(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        value: &str,
        form: KeyForm,
        doc: Option<u64>,
    ) -> Result<Vec<ValueHit>> {
        let folded;
        let value = match form {
            KeyForm::Exact => value,
            KeyForm::Folded => {
                folded = fold(value);
                &folded
            }
        };
        let (v, long) = cut(value);
        let mut out = Vec::new();
        for &p in paths {
            for &(f, self_folded) in Self::forms(form) {
                let mut from = value_prefix(p, f, v.as_bytes());
                from.extend_from_slice(&[0, 0]);
                let to = prefix_end(&from);
                // A short value only matches untruncated entries; a long one
                // only truncated ones, which the caller re-checks.
                self.scan(
                    snapshot,
                    &from,
                    to.as_deref(),
                    &mut out,
                    Filter {
                        doc,
                        require_full: Some(!long),
                        require_self_folded: self_folded,
                    },
                )
                .await?;
            }
        }
        out.sort();
        Ok(out)
    }

    /// Nodes on `paths` whose string value starts with `prefix`. With
    /// [`KeyForm::Folded`], the folded value must start with the folded
    /// `prefix`.
    pub async fn starts_with(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        prefix: &str,
        form: KeyForm,
        doc: Option<u64>,
    ) -> Result<Vec<ValueHit>> {
        let folded;
        let prefix = match form {
            KeyForm::Exact => prefix,
            KeyForm::Folded => {
                folded = fold(prefix);
                &folded
            }
        };
        let (v, long) = cut(prefix);
        let mut out = Vec::new();
        for &p in paths {
            for &(f, self_folded) in Self::forms(form) {
                let from = value_prefix(p, f, v.as_bytes());
                let to = prefix_end(&from);
                self.scan(
                    snapshot,
                    &from,
                    to.as_deref(),
                    &mut out,
                    Filter {
                        doc,
                        require_full: long.then_some(false),
                        require_self_folded: self_folded,
                    },
                )
                .await?;
            }
        }
        if long {
            for h in &mut out {
                h.certain = false;
            }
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
        let a = entry_key(1, KeyForm::Exact, b"ab", 7, &l);
        let b = entry_key(1, KeyForm::Exact, b"ab\0c", 7, &l);
        let c = entry_key(1, KeyForm::Exact, b"abc", 7, &l);
        assert!(a < b && b < c);
        assert_eq!(tail(&b).unwrap(), (7, l.clone()));
        assert_eq!(tail(&a).unwrap(), (7, l));
    }

    #[test]
    fn cut_respects_characters() {
        let s = "é".repeat(150);
        let (v, t) = cut(&s);
        assert!(t && v.len() <= MAX_KEY_VALUE && v.len() % 2 == 0);
        assert_eq!(cut("short"), ("short", false));
    }
}
