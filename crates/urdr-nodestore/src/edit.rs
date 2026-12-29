//! Writing only what an edit changed (work package U-08, decision
//! `partial-writes`).
//!
//! A new version of a document is compared with the old one record by
//! record ([`Changes`]), and only the chunks holding records that differ
//! are written again. A chunk that grows is cut in pieces, one that
//! shrinks is joined with its neighbour, so chunks stay near
//! [`CHUNK_TARGET`] bytes however often a document is edited.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use urdr_io::Fs;
use urdr_txn::Txn;

use crate::doc::StoredDocument;
use crate::error::{Result, corrupt};
use crate::ordpath::{AFTER_ALL, OrdPath};
use crate::record::{Record, encode};
use crate::store::{CHUNK_TARGET, DirEntry, DocStats, NodeStore, chunk_of, part_key};

/// A rewritten chunk with fewer bytes than this is joined with its
/// neighbour.
const CHUNK_MIN: usize = CHUNK_TARGET / 2;

/// Records rewritten together are cut into pieces when they hold more
/// bytes than this. More than [`CHUNK_TARGET`], so that a full chunk that
/// grows a little is not cut at once.
const CHUNK_MAX: usize = CHUNK_TARGET * 3 / 2;

/// How two versions of a document differ, as records.
///
/// Markup outside the data model has records without a label ([markers]);
/// each belongs to the next record with one, and those after the last to
/// the document's end. A node's records are its own and the markers in
/// front of it.
///
/// [markers]: crate::record::Body::Marker
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// The nodes whose records differ, by label: their new records, or
    /// `None` for a node that is gone.
    pub(crate) nodes: BTreeMap<OrdPath, Option<Vec<Record>>>,
    /// The markers at the document's end, when they differ.
    pub(crate) end: Option<Vec<Record>>,
}

/// The records of a document a node at a time: each node's label and
/// records, then the markers at the end.
struct Groups<'a> {
    records: &'a [Record],
}

impl<'a> Groups<'a> {
    /// The next node's records, or those at the end with no label.
    fn next(&mut self) -> (Option<&'a OrdPath>, &'a [Record]) {
        let n = self
            .records
            .iter()
            .position(|r| r.label.is_some())
            .map_or(self.records.len(), |i| i + 1);
        let (group, rest) = self.records.split_at(n);
        self.records = rest;
        (group.last().and_then(|r| r.label.as_ref()), group)
    }
}

impl Changes {
    /// How `new` differs from `old`, both all records of a version of one
    /// document, in document order.
    pub(crate) fn between(old: &[Record], new: &[Record]) -> Self {
        let (mut a, mut b) = (Groups { records: old }, Groups { records: new });
        let mut out = Self::default();
        let (mut x, mut y) = (a.next(), b.next());
        loop {
            let order = match (x.0, y.0) {
                (None, None) => break,
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some(l), Some(m)) => l.cmp(m),
            };
            match order {
                Ordering::Less => {
                    if let Some(l) = x.0 {
                        out.nodes.insert(l.clone(), None);
                    }
                    x = a.next();
                }
                Ordering::Greater => {
                    if let Some(m) = y.0 {
                        out.nodes.insert(m.clone(), Some(y.1.to_vec()));
                    }
                    y = b.next();
                }
                Ordering::Equal => {
                    if x.1 != y.1
                        && let Some(m) = y.0
                    {
                        out.nodes.insert(m.clone(), Some(y.1.to_vec()));
                    }
                    x = a.next();
                    y = b.next();
                }
            }
        }
        if x.1 != y.1 {
            out.end = Some(y.1.to_vec());
        }
        out
    }

    /// Whether the versions have the same records.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.end.is_none()
    }

    /// The nodes that are new, gone or changed, in document order. A node
    /// is among them when its own record or the markup in front of it
    /// differs, not when only something inside it does.
    pub fn labels(&self) -> impl Iterator<Item = &OrdPath> {
        self.nodes.keys()
    }

    /// `records`, a run of whole chunks of the old version, as the new one
    /// has them. `changed` are the changes of the nodes that belong in the
    /// run; `last` says whether it reaches the document's end.
    pub(crate) fn apply(
        records: Vec<Record>,
        changed: &[(&OrdPath, &Option<Vec<Record>>)],
        end: Option<&Vec<Record>>,
    ) -> Vec<Record> {
        let mut out = Vec::with_capacity(records.len());
        let mut changed = changed.iter().peekable();
        // The markers since the last node.
        let mut markers = Vec::new();
        for r in records {
            let Some(label) = &r.label else {
                markers.push(r);
                continue;
            };
            while let Some((_, new)) = changed.next_if(|(l, _)| *l < label) {
                out.extend(new.iter().flatten().cloned());
            }
            match changed.next_if(|(l, _)| *l == label) {
                Some((_, new)) => {
                    markers.clear();
                    out.extend(new.iter().flatten().cloned());
                }
                None => {
                    out.append(&mut markers);
                    out.push(r);
                }
            }
        }
        for (_, new) in changed {
            out.extend(new.iter().flatten().cloned());
        }
        match end {
            Some(new) => out.extend(new.iter().cloned()),
            None => out.append(&mut markers),
        }
        out
    }
}

/// A run of chunks of the old version to be written again.
struct Run {
    /// The chunks' places in the directory.
    from: usize,
    to: usize,
    /// Their new records.
    records: Vec<Record>,
    /// Bytes the records take, encoded.
    bytes: usize,
}

fn encoded_len(records: &[Record]) -> usize {
    let mut buf = Vec::new();
    let mut prev = None;
    for r in records {
        encode(r, prev, &mut buf);
        if r.label.is_some() {
            prev = r.label.as_ref();
        }
    }
    buf.len()
}

/// Cuts `records`, which take `bytes` bytes, into the chunks to write: the
/// bytes of each and its last label.
fn cut(records: &[Record], bytes: usize) -> Vec<(Vec<u8>, Option<&OrdPath>)> {
    let pieces = if bytes <= CHUNK_MAX {
        1
    } else {
        bytes.div_ceil(CHUNK_TARGET)
    };
    let target = bytes.div_ceil(pieces);
    let mut out = Vec::with_capacity(pieces);
    let mut chunk = Vec::with_capacity(target + 256);
    let mut prev = None;
    for (i, r) in records.iter().enumerate() {
        encode(r, prev, &mut chunk);
        let Some(label) = &r.label else { continue };
        prev = Some(label);
        if chunk.len() >= target && i + 1 < records.len() {
            out.push((std::mem::take(&mut chunk), prev.take()));
        }
    }
    if !chunk.is_empty() {
        out.push((chunk, prev));
    }
    out
}

impl<F: Fs + Clone> NodeStore<F> {
    /// Writes `changes` to document `doc`: only the chunks holding what
    /// changed. When that is more than half of them, nothing is written and
    /// `None` returned, for the caller to write the document whole, unless
    /// the changes were found from only a `part` of it.
    pub(crate) async fn write_changes(
        &self,
        txn: &Txn<F>,
        doc: u64,
        changes: &Changes,
        part: Option<&StoredDocument>,
    ) -> Result<Option<DocStats>> {
        let mut dir = self.directory(txn.snapshot(), doc).await?;
        let Some(end) = dir.len().checked_sub(1) else {
            return Ok(None);
        };
        // The changes by chunk.
        let changed: Vec<(&OrdPath, &Option<Vec<Record>>)> = changes.nodes.iter().collect();
        let mut touched: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
        for (n, (label, _)) in changed.iter().enumerate() {
            let at = chunk_of(&dir, label.as_bytes());
            match touched.last_mut() {
                Some((i, range)) if *i == at => range.end = n + 1,
                _ => touched.push((at, n..n + 1)),
            }
        }
        if changes.end.is_some() && touched.last().is_none_or(|(i, _)| *i != end) {
            touched.push((end, changed.len()..changed.len()));
        }
        if part.is_none() && dir.len() > 2 && touched.len() > dir.len() / 2 {
            return Ok(None);
        }
        let runs = self.runs(txn, doc, &dir, touched, changes, part).await?;

        let mut next_id = dir
            .iter()
            .map(|e| e.chunk)
            .max()
            .and_then(|m| m.checked_add(1));
        let mut added = Vec::new();
        for run in &runs {
            let old = &dir[run.from..run.to];
            let last = run.to == dir.len();
            let mut ids = old.iter().map(|e| e.chunk);
            let pieces = cut(&run.records, run.bytes);
            let count = pieces.len();
            let mut written = Vec::with_capacity(count);
            for (i, (bytes, label)) in pieces.into_iter().enumerate() {
                let id = match ids.next() {
                    Some(id) => id,
                    None => {
                        let id = next_id.ok_or_else(|| corrupt("too many chunks"))?;
                        next_id = id.checked_add(1);
                        id
                    }
                };
                // The last chunk is found for every label after the others.
                let label = if last && i + 1 == count {
                    None
                } else {
                    Some(label.ok_or_else(|| corrupt("a chunk ends without a node"))?)
                };
                written.push(self.write_chunk(txn, doc, id, label, &bytes).await?);
            }
            for e in old {
                let now = written.iter().find(|w| w.chunk == e.chunk);
                for part in now.map_or(0, |w| w.parts)..e.parts {
                    self.chunks
                        .delete(txn, &part_key(doc, e.chunk, part))
                        .await?;
                }
                if !written.iter().any(|w| w.end == e.end) {
                    let mut key = doc.to_be_bytes().to_vec();
                    key.extend_from_slice(&e.end);
                    self.dir.delete(txn, &key).await?;
                }
            }
            added.push(written);
        }
        // The directory as it is now, for the document's size.
        for (run, written) in runs.iter().zip(added).rev() {
            dir.splice(run.from..run.to, written);
        }
        debug_assert_eq!(dir.last().map(|e| &e.end[..]), Some(&[AFTER_ALL][..]));
        Ok(Some(DocStats {
            nodes: 0,
            chunks: dir.len(),
            bytes: dir.iter().map(|e| e.raw.unwrap_or(e.len)).sum(),
            stored: dir.iter().map(|e| e.len).sum(),
        }))
    }

    /// The runs of chunks to write again, in order, given for each chunk
    /// with changes which of `changes` are in it: runs that would be small
    /// take in the chunk after them, or before them at the document's end.
    async fn runs(
        &self,
        txn: &Txn<F>,
        doc: u64,
        dir: &[DirEntry],
        touched: Vec<(usize, std::ops::Range<usize>)>,
        changes: &Changes,
        part: Option<&StoredDocument>,
    ) -> Result<Vec<Run>> {
        let changed: Vec<(&OrdPath, &Option<Vec<Record>>)> = changes.nodes.iter().collect();
        let read = async |i: usize, range: std::ops::Range<usize>| -> Result<Vec<Record>> {
            let mut records = Vec::new();
            self.fetch_chunk(txn.snapshot(), doc, &dir[i])
                .await?
                .decode_into(doc, &mut records)?;
            // A node that is there but was not in what the edit read is
            // one it knows nothing of, and must never replace.
            if let Some(part) = part {
                let unknown = records.iter().filter_map(|r| r.label.as_ref()).find(|l| {
                    changed[range.clone()]
                        .binary_search_by(|(c, _)| (*c).cmp(l))
                        .is_ok()
                        && part.find(l).is_none()
                });
                if let Some(l) = unknown {
                    return Err(corrupt(format!(
                        "an edit of document {doc} would replace node {l}, which it did not read"
                    )));
                }
            }
            let end = changes.end.as_ref().filter(|_| i + 1 == dir.len());
            if range.is_empty() && end.is_none() {
                return Ok(records);
            }
            Ok(Changes::apply(records, &changed[range], end))
        };
        let mut runs: Vec<Run> = Vec::new();
        let mut touched = touched.into_iter().peekable();
        while let Some((i, range)) = touched.next() {
            let records = read(i, range).await?;
            let mut run = Run {
                from: i,
                to: i + 1,
                bytes: encoded_len(&records),
                records,
            };
            while run.bytes < CHUNK_MIN && run.to < dir.len() {
                let range = touched
                    .next_if(|(i, _)| *i == run.to)
                    .map_or(0..0, |(_, r)| r);
                run.records.extend(read(run.to, range).await?);
                run.to += 1;
                run.bytes = encoded_len(&run.records);
            }
            while run.bytes < CHUNK_MIN && run.from > 0 {
                let mut before = match runs.pop_if(|r| r.to == run.from) {
                    Some(r) => r,
                    None => Run {
                        from: run.from - 1,
                        to: run.from,
                        records: read(run.from - 1, 0..0).await?,
                        bytes: 0,
                    },
                };
                before.records.append(&mut run.records);
                before.to = run.to;
                before.bytes = encoded_len(&before.records);
                run = before;
            }
            runs.push(run);
        }
        Ok(runs)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use std::collections::HashSet;
    use std::path::Path;

    use urdr_bufmgr::BufferConfig;
    use urdr_sim::{Sim, SimFs, SimHandle};
    use urdr_txn::{Database, DbConfig, Snapshot};
    use urdr_wal::WalConfig;

    use super::*;
    use crate::record::{Body, Segment};

    async fn create(fs: &SimFs, pages: usize) -> Database<SimFs> {
        let config = DbConfig {
            buffer: BufferConfig {
                capacity: pages,
                max_pages: 1 << 16,
            },
            wal: WalConfig {
                segment_size: 4 * 1024 * 1024,
            },
        };
        Database::create(fs, Path::new("/db"), *b"nodestore-edits!", config)
            .await
            .unwrap()
    }

    /// Words that hardly repeat, about `len` bytes of them.
    fn words(h: &SimHandle, len: u64) -> String {
        let mut out = format!("{:x}", h.random_u64());
        while (out.len() as u64) < len {
            out.push_str(&format!(" {:x}", h.random_u64()));
        }
        out
    }

    fn text(h: &SimHandle) -> Body {
        let len = match h.random_below(40) {
            0 => 20_000,
            1..4 => h.random_below(6_000),
            _ => h.random_below(400),
        };
        Body::Text(vec![Segment::Text(words(h, len))])
    }

    fn marker(h: &SimHandle) -> Record {
        let len = h.random_below(100);
        Record {
            label: None,
            body: Body::Marker {
                depth: 1,
                segments: vec![Segment::Text(words(h, len))],
            },
        }
    }

    /// Edits near a few places of the document's records: new text, nodes
    /// added and removed, markup in front of nodes and at the end.
    fn edit(h: &SimHandle, old: &[Record], stamp: &mut u64) -> Vec<Record> {
        let mut out = old.to_vec();
        for _ in 0..1 + h.random_below(3) {
            let mut at = h.random_below(out.len() as u64 + 1) as usize;
            let run = 1 + h.random_below(if h.random_chance(0.2) { 150 } else { 6 });
            let what = h.random_below(5);
            for _ in 0..run {
                at = at.clamp(2, out.len());
                match what {
                    // The root element and the document stay.
                    0 | 1 if at < out.len() => {
                        if what == 0 {
                            out.remove(at);
                        } else if out[at].label.is_some() {
                            out[at].body = text(h);
                        }
                        at += usize::from(what == 1);
                    }
                    2 => {
                        out.insert(at, marker(h));
                        at += 1;
                    }
                    3 | 4 => {
                        let label = |r: &Record| r.label.clone();
                        let before = out[2..at].iter().rev().find_map(label);
                        let after = out[at..].iter().find_map(label);
                        let root = out[1].label.clone().unwrap();
                        *stamp += 1;
                        let new = root
                            .between(before.as_ref(), after.as_ref(), *stamp, 1)
                            .unwrap();
                        out.insert(
                            at,
                            Record {
                                label: new.into_iter().next(),
                                body: text(h),
                            },
                        );
                        at += 1;
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// The document's records and its directory, with everything the store
    /// promises about them checked.
    async fn checked(
        db: &Database<SimFs>,
        store: &NodeStore<SimFs>,
        snapshot: &Snapshot,
    ) -> (Vec<Record>, Vec<DirEntry>) {
        let dir = store.directory(snapshot, 1).await.unwrap();
        let mut all = Vec::new();
        let mut parts = 0;
        for (i, e) in dir.iter().enumerate() {
            let mut records = Vec::new();
            let chunk = store.fetch_chunk(snapshot, 1, e).await.unwrap();
            chunk.decode_into(1, &mut records).unwrap();
            assert_eq!(e.raw.unwrap_or(e.len), encoded_len(&records));
            let last = records.last().unwrap().label.as_ref();
            if i + 1 == dir.len() {
                assert_eq!(e.end, [AFTER_ALL]);
            } else {
                assert_eq!(e.end, last.unwrap().as_bytes());
            }
            parts += usize::from(e.parts);
            all.extend(records);
        }
        assert!(dir.windows(2).all(|w| w[0].end < w[1].end));
        let ids: HashSet<u32> = dir.iter().map(|e| e.chunk).collect();
        assert_eq!(ids.len(), dir.len());
        // Nothing is left of chunks that are gone.
        let stored = store.chunks.range(db, snapshot, b"", None).await.unwrap();
        assert_eq!(stored.len(), parts);
        (all, dir)
    }

    async fn many_edits(h: SimHandle, fs: SimFs) {
        let db = create(&fs, 256).await;
        let store = NodeStore::open(&db).await.unwrap();
        let mut xml = String::from("<r>");
        for _ in 0..h.random_below(400) {
            xml.push_str("<e/>");
        }
        xml.push_str("</r>");
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, xml.as_bytes()).await.unwrap();
        txn.commit().await.unwrap();
        let mut stamp = 1000;
        let (mut old, _) = checked(&db, &store, &db.snapshot()).await;
        let mut parts_written = 0;
        for _ in 0..40 {
            let new = edit(&h, &old, &mut stamp);
            let changes = Changes::between(&old, &new);
            assert_eq!(changes.is_empty(), old == new);
            let earlier = db.snapshot();
            let (_, before) = checked(&db, &store, &earlier).await;
            let txn = db.begin().await.unwrap();
            let stats = store.write_changes(&txn, 1, &changes, None).await.unwrap();
            let now = txn.snapshot().clone();
            if stats.is_none() {
                assert_eq!(checked(&db, &store, &now).await.0, old);
                let names = store.name_table().await.unwrap().map().clone();
                store.delete(&txn, 1).await.unwrap();
                store
                    .write_records(&txn, 1, new.clone(), names)
                    .await
                    .unwrap();
            }
            let (read, dir) = checked(&db, &store, &now).await;
            assert!(read == new);
            if let Some(s) = stats {
                parts_written += 1;
                assert_eq!(s.chunks, dir.len());
                let bytes: usize = dir.iter().map(|e| e.raw.unwrap_or(e.len)).sum();
                assert_eq!((s.bytes, s.nodes), (bytes, 0));
                // Chunks stay near the size they are first written with.
                assert!(
                    dir.len() <= bytes / (CHUNK_MIN / 2) + 2,
                    "{} chunks for {bytes} bytes",
                    dir.len()
                );
                let far = |e: &&DirEntry| {
                    changes
                        .labels()
                        .all(|l| before[chunk_of(&before, l.as_bytes())].chunk != e.chunk)
                };
                // Only chunks with a change and their neighbours differ.
                let same: HashSet<_> = dir.iter().map(|e| (e.chunk, &e.end)).collect();
                let moved = before
                    .iter()
                    .filter(far)
                    .filter(|e| !same.contains(&(e.chunk, &e.end)));
                assert!(moved.count() <= 2 * changes.nodes.len() + 1);
            }
            assert!(checked(&db, &store, &earlier).await.0 == old);
            txn.commit().await.unwrap();
            old = new;
        }
        assert!(parts_written > 5, "{parts_written} of 40 edits in parts");
    }

    #[test]
    fn edits_write_parts_and_leave_what_a_rewrite_would() {
        for seed in 1..=12 {
            let sim = Sim::new(seed);
            let (h, fs) = (sim.handle(), sim.fs());
            sim.handle().block_on(many_edits(h, fs)).unwrap();
        }
    }

    /// Edits `edits` paragraphs of a document, one at a time, all over it:
    /// as many new as gone, and most with other text.
    async fn worn(h: SimHandle, fs: SimFs, edits: usize) {
        let db = create(&fs, 4096).await;
        let store = NodeStore::open(&db).await.unwrap();
        let mut xml = String::from("<r>");
        for _ in 0..5_000 {
            let len = h.random_below(400);
            xml.push_str(&format!("<p>{}</p>", words(&h, len)));
        }
        xml.push_str("</r>");
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, xml.as_bytes()).await.unwrap();
        txn.commit().await.unwrap();
        let (records, _) = checked(&db, &store, &db.snapshot()).await;
        let root = records[1].label.clone().unwrap();
        let paragraph = records[2].body.clone();
        // Each paragraph's record and its text's.
        let mut texts: Vec<[Record; 2]> = records[2..]
            .chunks(2)
            .map(|c| [c[0].clone(), c[1].clone()])
            .collect();
        for n in 0..edits {
            let at = h.random_below(texts.len() as u64) as usize;
            let label = |i: usize| texts.get(i).and_then(|t| t[0].label.clone());
            let len = h.random_below(400);
            let body = Body::Text(vec![Segment::Text(words(&h, len))]);
            let mut changes = Changes::default();
            match n % 4 {
                0 => {
                    let new = root
                        .between(
                            label(at).as_ref(),
                            label(at + 1).as_ref(),
                            n as u64 + 9_000,
                            1,
                        )
                        .unwrap()
                        .remove(0);
                    let new = [
                        Record {
                            label: Some(new.clone()),
                            body: paragraph.clone(),
                        },
                        Record {
                            label: Some(new.child(1)),
                            body,
                        },
                    ];
                    for r in &new {
                        let l = r.label.clone().unwrap();
                        changes.nodes.insert(l, Some(vec![r.clone()]));
                    }
                    texts.insert(at + 1, new);
                }
                1 => {
                    for r in texts.remove(at) {
                        changes.nodes.insert(r.label.unwrap(), None);
                    }
                }
                _ => {
                    let r = &mut texts[at][1];
                    r.body = body;
                    let l = r.label.clone().unwrap();
                    changes.nodes.insert(l, Some(vec![r.clone()]));
                }
            }
            let txn = db.begin().await.unwrap();
            let done = store.write_changes(&txn, 1, &changes, None).await.unwrap();
            assert!(done.is_some());
            txn.commit().await.unwrap();
            // As the server does beside the requests.
            if n % 500 == 499 {
                db.collect_garbage().await.unwrap();
            }
        }
        let (now, dir) = checked(&db, &store, &db.snapshot()).await;
        assert!(now[2..] == texts.concat());
        // As a store of the same records would cut them.
        let names = store.name_table().await.unwrap().map().clone();
        let txn = db.begin().await.unwrap();
        let (fresh, _) = store.write_records(&txn, 2, now, names).await.unwrap();
        txn.commit().await.unwrap();
        let mut took = [std::time::Duration::ZERO; 2];
        let snapshot = db.snapshot();
        for _ in 0..40 {
            for (doc, t) in [1, 2].into_iter().zip(&mut took) {
                let start = std::time::Instant::now();
                store.read(&snapshot, doc).await.unwrap().unwrap();
                *t += start.elapsed();
            }
        }
        println!(
            "{edits} edits: {} chunks, new {}; reads {took:?}",
            dir.len(),
            fresh.chunks
        );
        assert!(dir.len() * 10 <= fresh.chunks * 12);
    }

    /// `URDR_WEAR_EDITS` sets the number of edits.
    #[test]
    fn a_document_edited_often_is_cut_like_a_new_one() {
        let edits = std::env::var("URDR_WEAR_EDITS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(2_000);
        let sim = Sim::new(3);
        let (h, fs) = (sim.handle(), sim.fs());
        sim.handle().block_on(worn(h, fs, edits)).unwrap();
    }

    #[test]
    fn changes_name_nodes_whose_markup_differs() {
        let l = |o: &[i64]| Some(OrdPath::from_ordinals(o));
        let node = |label: Option<OrdPath>, text: &str| Record {
            label,
            body: Body::Comment(text.to_owned()),
        };
        let old = [node(l(&[1]), "a"), node(l(&[3]), "b"), node(None, "end")];
        assert!(Changes::between(&old, &old).is_empty());
        let new = [
            node(l(&[1]), "a"),
            node(None, "m"),
            node(l(&[3]), "b"),
            node(l(&[5]), "c"),
        ];
        let c = Changes::between(&old, &new);
        let labels: Vec<_> = c.labels().cloned().map(Some).collect();
        assert_eq!(labels, [l(&[3]), l(&[5])]);
        assert_eq!(c.end, Some(vec![]));
        assert_eq!(c.nodes.values().flatten().flatten().count(), 3);
        let back = Changes::between(&new, &old);
        assert_eq!(back.nodes[&l(&[5]).unwrap()], None);
        assert_eq!(back.end, Some(vec![old[2].clone()]));
    }
}
