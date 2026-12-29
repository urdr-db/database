//! Changing single nodes in the lists of the path and value indexes
//! (work package U-08, decision `partial-writes`).
//!
//! Both indexes file a document's nodes in lists under a *head* (the path
//! and document, or the path, value and document): an entry's key is the
//! head and the first node's label, its value the nodes after that, each
//! label written as what it shares with the one before and the rest. An
//! edit reads the lists its nodes are or belong in, and writes those
//! lists again. A list that grows past its size is cut in pieces of even
//! size, and one that shrinks to little takes in the one after it, so the
//! lists of an edited document stay about as full as those of a new one.
//! Where they are cut depends on its edits, though, so its entries are
//! found by their heads, never by working out where lists begin.

use std::collections::BTreeMap;

use urdr_io::Fs;
use urdr_nodestore::OrdPath;
use urdr_txn::{Database, Snapshot, Txn, VTree, prefix_end};

use crate::path::{LIST_BYTES, Result, corrupt, fits, put_label, varint};

/// A list is written in one piece up to this many bytes: a little more
/// than [`LIST_BYTES`], so that a list closed when it got full is not cut
/// at the first node added to it.
const LIST_MAX: usize = LIST_BYTES + LIST_BYTES / 8;

/// A list of fewer bytes takes in the one after it.
const LIST_MIN: usize = LIST_BYTES / 4;

/// Reads the bytes a node has after its label in a list, from `at` on:
/// where they end.
pub(crate) type NodeEnd = fn(&[u8], usize) -> Result<usize>;

/// The nodes of a path index list, and of wrapper markers in the value
/// index: labels only.
pub(crate) fn labels_only(_: &[u8], at: usize) -> Result<usize> {
    Ok(at)
}

/// The changes of the nodes under one head, by label: a node's new bytes
/// after its label, or `None` for one that is gone.
pub(crate) type ListChanges = BTreeMap<OrdPath, Option<Vec<u8>>>;

/// A node of a list: its label's bytes and the bytes after it.
type Node = (Vec<u8>, Vec<u8>);

/// Appends the nodes of the entry with first label `first` and value `v`.
fn nodes_of(first: &[u8], v: &[u8], node_end: NodeEnd, out: &mut Vec<Node>) -> Result<()> {
    let short = || corrupt("index list is cut short");
    let mut label = first.to_vec();
    let mut at = 0;
    loop {
        let end = node_end(v, at)?;
        let bytes = v.get(at..end).ok_or_else(short)?;
        out.push((label.clone(), bytes.to_vec()));
        at = end;
        if at >= v.len() {
            return Ok(());
        }
        let shared = varint(v, &mut at)?;
        let len = varint(v, &mut at)?;
        let end = at.checked_add(len).ok_or_else(short)?;
        let rest = v.get(at..end).ok_or_else(short)?;
        if shared > label.len() {
            return Err(corrupt("index list shares more than its label"));
        }
        label.truncate(shared);
        label.extend_from_slice(rest);
        at = end;
    }
}

/// `nodes` as entries under `head`: one, or several of about the same
/// size when they take more than [`LIST_MAX`] bytes or do not fit.
fn entries(head: &[u8], nodes: &[Node]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut bytes = 0;
    let mut prev: &[u8] = &[];
    let mut more = Vec::new();
    for (label, rest) in nodes {
        more.clear();
        put_label(prev, label, &mut more);
        bytes += more.len() + rest.len();
        prev = label;
    }
    let pieces = if bytes <= LIST_MAX {
        1
    } else {
        bytes.div_ceil(LIST_BYTES)
    };
    let target = bytes.div_ceil(pieces);
    let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(pieces);
    let mut prev: &[u8] = &[];
    for (label, rest) in nodes {
        more.clear();
        put_label(prev, label, &mut more);
        more.extend_from_slice(rest);
        prev = label;
        match out.last_mut() {
            Some((k, list)) if (pieces == 1 || list.len() < target) && fits(k, list, &more) => {
                list.extend_from_slice(&more);
            }
            _ => {
                let mut k = Vec::with_capacity(head.len() + label.len());
                k.extend_from_slice(head);
                k.extend_from_slice(label);
                out.push((k, rest.clone()));
            }
        }
    }
    out
}

/// Makes `changes` to the nodes under `head` in `tree`. `node_end` finds
/// the end of a node's bytes. A node to remove that is not there is left
/// out.
pub(crate) async fn edit<F: Fs + Clone>(
    tree: &VTree,
    txn: &Txn<F>,
    head: &[u8],
    changes: &ListChanges,
    node_end: NodeEnd,
) -> Result<()> {
    let db = txn.database();
    let snapshot = txn.snapshot();
    let end = prefix_end(head);
    let entry_after = async |key: &[u8]| -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        // The first key after `key`: the shortest one that sorts so.
        let mut from = key.to_vec();
        from.push(0);
        let mut found = tree
            .range_limit(db, snapshot, &from, end.as_deref(), 1)
            .await?;
        Ok(found.pop())
    };
    let first_of = |k: &[u8]| -> Result<Vec<u8>> {
        k.get(head.len()..)
            .filter(|l| !l.is_empty())
            .map(<[u8]>::to_vec)
            .ok_or_else(|| corrupt("index list has no first label"))
    };
    let mut changes = changes
        .iter()
        .map(|(l, new)| (l.as_bytes(), new))
        .peekable();
    while let Some(&(label, _)) = changes.peek() {
        // The list the label is or belongs in: the last that starts at or
        // before it, else the first.
        let mut upto = head.to_vec();
        upto.extend_from_slice(label);
        upto.push(0);
        let found = match tree.before(db, snapshot, head, &upto).await? {
            Some(e) => Some(e),
            None => entry_after(head).await?,
        };
        let mut old_keys = Vec::new();
        let mut old = Vec::new();
        let mut next = None;
        if let Some((k, v)) = found {
            nodes_of(&first_of(&k)?, &v, node_end, &mut old)?;
            next = entry_after(&k).await?;
            old_keys.push((k, v));
        }
        let mut nodes = Vec::with_capacity(old.len() + 1);
        loop {
            // The changes before the next list belong here.
            let limit = match &next {
                Some((k, _)) => Some(first_of(k)?),
                None => None,
            };
            let mut here = std::iter::from_fn(|| {
                changes.next_if(|(l, _)| limit.as_ref().is_none_or(|end| *l < &end[..]))
            })
            .peekable();
            for node in old.drain(..) {
                while let Some((l, new)) = here.next_if(|(l, _)| *l < &node.0[..]) {
                    nodes.extend(new.iter().map(|n| (l.to_vec(), n.clone())));
                }
                match here.next_if(|(l, _)| *l == &node.0[..]) {
                    Some((l, new)) => nodes.extend(new.iter().map(|n| (l.to_vec(), n.clone()))),
                    None => nodes.push(node),
                }
            }
            for (l, new) in here {
                nodes.extend(new.iter().map(|n| (l.to_vec(), n.clone())));
            }
            let bytes: usize = nodes.iter().map(|(_, rest)| rest.len() + 4).sum();
            if nodes.is_empty() || bytes >= LIST_MIN {
                break;
            }
            let Some((k, v)) = next.take() else { break };
            nodes_of(&first_of(&k)?, &v, node_end, &mut old)?;
            next = entry_after(&k).await?;
            old_keys.push((k, v));
        }
        let new = entries(head, &nodes);
        for (k, _) in &old_keys {
            if !new.iter().any(|(n, _)| n == k) {
                tree.delete(txn, k).await?;
            }
        }
        for e in &new {
            if !old_keys.contains(e) {
                tree.put(txn, &e.0, &e.1).await?;
            }
        }
    }
    Ok(())
}

/// Whether node `label` is filed under `head`.
pub(crate) async fn has<F: Fs + Clone>(
    tree: &VTree,
    db: &Database<F>,
    snapshot: &Snapshot,
    head: &[u8],
    label: &OrdPath,
    node_end: NodeEnd,
) -> Result<bool> {
    let mut upto = head.to_vec();
    upto.extend_from_slice(label.as_bytes());
    upto.push(0);
    let Some((k, v)) = tree.before(db, snapshot, head, &upto).await? else {
        return Ok(false);
    };
    let mut nodes = Vec::new();
    nodes_of(&k[head.len()..], &v, node_end, &mut nodes)?;
    Ok(nodes.iter().any(|(l, _)| l == label.as_bytes()))
}

/// Removes every entry under `head`.
pub(crate) async fn remove<F: Fs + Clone>(tree: &VTree, txn: &Txn<F>, head: &[u8]) -> Result<()> {
    for (k, _) in tree.prefix(txn.database(), txn.snapshot(), head).await? {
        tree.delete(txn, &k).await?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use std::path::Path;

    use urdr_bufmgr::BufferConfig;
    use urdr_sim::{Sim, SimFs, SimHandle};
    use urdr_txn::{Database, DbConfig};
    use urdr_wal::WalConfig;

    use super::*;

    /// The nodes in this test have a length byte and that many bytes.
    fn counted(v: &[u8], at: usize) -> Result<usize> {
        let n = v.get(at).ok_or_else(|| corrupt("no length"))?;
        Ok(at + 1 + usize::from(*n))
    }

    async fn many_edits(h: SimHandle, fs: SimFs, labels: bool) {
        let config = DbConfig {
            buffer: BufferConfig {
                capacity: 256,
                max_pages: 1 << 16,
            },
            wal: WalConfig {
                segment_size: 4 * 1024 * 1024,
            },
        };
        let db = Database::create(&fs, Path::new("/db"), *b"urdr-index-lists", config)
            .await
            .unwrap();
        let tree = VTree::named(&db, "lists").await.unwrap();
        let node_end: NodeEnd = if labels { labels_only } else { counted };
        // Lists of other heads on both sides stay as they are.
        let txn = db.begin().await.unwrap();
        for k in [&b"head-a\x02\x03"[..], b"head-c\x02\x03"] {
            tree.put(&txn, k, b"other").await.unwrap();
        }
        txn.commit().await.unwrap();
        let mut model: BTreeMap<OrdPath, Vec<u8>> = BTreeMap::new();
        for round in 0..60 {
            let mut changes = ListChanges::new();
            // Grows first, shrinks at the end.
            let gone = if round < 30 { 0.3 } else { 0.8 };
            let near = h.random_below(1500);
            let width = if h.random_chance(0.5) { 1500 } else { 20 };
            for _ in 0..1 + h.random_below(120) {
                let n = ((near + h.random_below(width)) % 1500) as i64;
                let label = OrdPath::from_ordinals(&[1, 2 * n + 1]);
                let new = (!h.random_chance(gone)).then(|| {
                    if labels {
                        return Vec::new();
                    }
                    let len = h.random_below(if h.random_chance(0.1) { 250 } else { 5 });
                    let mut b = vec![len as u8];
                    b.extend((0..len).map(|_| h.random_below(256) as u8));
                    b
                });
                changes.insert(label, new);
            }
            let txn = db.begin().await.unwrap();
            edit(&tree, &txn, b"head-b", &changes, node_end)
                .await
                .unwrap();
            txn.commit().await.unwrap();
            for (l, new) in changes {
                match new {
                    Some(b) => model.insert(l, b),
                    None => model.remove(&l),
                };
            }
            let stored = tree.prefix(&db, &db.snapshot(), b"head-b").await.unwrap();
            let mut nodes = Vec::new();
            for (k, v) in &stored {
                nodes_of(&k[6..], v, node_end, &mut nodes).unwrap();
            }
            let want: Vec<Node> = model
                .iter()
                .map(|(l, b)| (l.as_bytes().to_vec(), b.clone()))
                .collect();
            assert!(nodes == want, "round {round}");
            // The lists stay about as full as new ones.
            let bytes: usize = stored.iter().map(|(_, v)| v.len()).sum();
            assert!(
                stored.len() <= bytes / (LIST_MIN / 2) + 2,
                "{} lists for {bytes} bytes",
                stored.len()
            );
        }
        let all = tree.prefix(&db, &db.snapshot(), b"head").await.unwrap();
        let others = all.iter().filter(|(_, v)| v == b"other").count();
        assert_eq!(others, 2);
        let txn = db.begin().await.unwrap();
        remove(&tree, &txn, b"head-b").await.unwrap();
        txn.commit().await.unwrap();
        let left = tree.prefix(&db, &db.snapshot(), b"head").await.unwrap();
        assert_eq!(left.len(), 2);
    }

    #[test]
    fn edited_lists_hold_what_new_ones_would() {
        for seed in 1..=16 {
            let sim = Sim::new(seed);
            let (h, fs) = (sim.handle(), sim.fs());
            sim.handle()
                .block_on(many_edits(h, fs, seed % 2 == 0))
                .unwrap();
        }
    }

    #[test]
    fn damaged_lists_are_refused() {
        let mut out = Vec::new();
        nodes_of(b"a", &[1, 1, b'x', 0, 1, b'y'], labels_only, &mut out).unwrap();
        let labels: Vec<&[u8]> = out.iter().map(|(l, _)| &l[..]).collect();
        assert_eq!(labels, [&b"a"[..], b"ax", b"y"]);
        for v in [&[0u8, 9, b'x'][..], &[7, 1, b'x'], &[0x80]] {
            nodes_of(b"a", v, labels_only, &mut out).unwrap_err();
        }
        nodes_of(b"a", &[3, 1], counted, &mut out).unwrap_err();
    }
}
