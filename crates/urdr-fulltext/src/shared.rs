//! Shared postings records: one term's postings of many documents
//! together (decision `fulltext-shared-records`).
//!
//! New documents get records of their own, one or more per term, so two
//! transactions storing different documents never write the same record.
//! Most of those records are tiny, and the key and page slot of each
//! cost far more than its data. Packing (before compaction) moves each
//! term's postings into shared records of up to about 640 bytes that hold
//! many documents. An index built over documents already stored writes
//! its postings into shared records at once ([`FullTextIndex::build`]).
//!
//! [`FullTextIndex::build`]: crate::FullTextIndex::build
//!
//! A shared record's key is the index ID, the term, and the document,
//! unit and position of the *last* position it holds, so the record that
//! holds a given document is the first whose key is at or after that
//! document. Its value is a list of groups, one per document: the
//! document (its ID in the record's first group, the gap from the
//! previous group's after), the number of pieces, and the pieces as in a
//! document's own records (unit, its number of words, positions).

use urdr_index::Result;
use urdr_txn::VTree;

use crate::index::corrupt;
use crate::index::{RECORD_BYTES, put_doc, put_varint, skip_varints, varint};

/// One unit's postings: document, unit, the unit's number of words, and
/// the term's positions in it, in order.
pub(crate) type Posting = (u64, u32, u32, Vec<u32>);

/// Most bytes the end of a shared key takes: three numbers written like
/// document IDs.
const KEY_TAIL: usize = 27;

/// Most positions in one piece.
const PIECE: usize = 64;

fn put_piece(out: &mut Vec<u8>, unit_gap: u32, words: u32, positions: &[u32]) {
    put_varint(unit_gap as usize, out);
    put_varint(words as usize, out);
    put_varint(positions.len(), out);
    let mut prev = 0u32;
    for &p in positions {
        put_varint((p - prev) as usize, out);
        prev = p;
    }
}

/// Builds the shared records of one term, whose key prefix (index ID and
/// term) is `prefix`, from its postings in (document, unit) order.
pub(crate) fn encode(prefix: &[u8], postings: &[Posting]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let limit = RECORD_BYTES.min(VTree::max_value(prefix.len() + KEY_TAIL));
    let mut out = Vec::new();
    // The record being filled, its previous group's document, and its
    // last (document, unit, position).
    let mut value: Vec<u8> = Vec::new();
    let mut prev_doc: Option<u64> = None;
    let mut last = (0u64, 0u32, 0u32);
    let finish = |value: &mut Vec<u8>, last: (u64, u32, u32), out: &mut Vec<(Vec<u8>, Vec<u8>)>| {
        let mut k = prefix.to_vec();
        put_doc(&mut k, last.0);
        put_doc(&mut k, u64::from(last.1));
        put_doc(&mut k, u64::from(last.2));
        out.push((k, std::mem::take(value)));
    };
    let mut at = 0;
    while at < postings.len() {
        let doc = postings[at].0;
        let end = postings[at..]
            .iter()
            .position(|p| p.0 != doc)
            .map_or(postings.len(), |n| at + n);
        // The document's pieces: (unit, words, positions).
        let pieces: Vec<(u32, u32, &[u32])> = postings[at..end]
            .iter()
            .flat_map(|(_, u, w, ps)| ps.chunks(PIECE).map(move |c| (*u, *w, c)))
            .collect();
        let mut p = 0;
        while p < pieces.len() {
            // As many pieces as fit in what is left of the record.
            let mut head = Vec::new();
            put_varint(
                match prev_doc {
                    Some(d) => (doc - d) as usize,
                    None => doc as usize,
                },
                &mut head,
            );
            let mut body = Vec::new();
            let mut n = 0;
            let mut prev_unit = 0u32;
            while p + n < pieces.len() {
                let (u, w, ps) = pieces[p + n];
                let mut piece = Vec::new();
                put_piece(&mut piece, u - prev_unit, w, ps);
                // The piece count takes at most 3 bytes.
                if value.len() + head.len() + 3 + body.len() + piece.len() > limit {
                    break;
                }
                body.extend_from_slice(&piece);
                prev_unit = u;
                n += 1;
            }
            if n == 0 {
                if value.is_empty() {
                    // Cannot happen: a piece is far smaller than a record.
                    break;
                }
                finish(&mut value, last, &mut out);
                prev_doc = None;
                continue;
            }
            value.extend_from_slice(&head);
            put_varint(n, &mut value);
            value.extend_from_slice(&body);
            let (u, _, ps) = pieces[p + n - 1];
            last = (doc, u, ps[ps.len() - 1]);
            prev_doc = Some(doc);
            p += n;
        }
        at = end;
    }
    if !value.is_empty() {
        finish(&mut value, last, &mut out);
    }
    out
}

/// Calls `f` with each (document, unit, words, positions) of a shared
/// record's value, in order.
pub(crate) fn decode(v: &[u8], mut f: impl FnMut(u64, u32, u32, Vec<u32>)) -> Result<()> {
    decode_each(v, |d, u, w, ps| f(d, u, w, ps.to_vec()))
}

/// Calls `f` with each (document, unit, words, positions) of a shared
/// record's value, in order, the positions borrowed.
pub(crate) fn decode_each(v: &[u8], f: impl FnMut(u64, u32, u32, &[u32])) -> Result<()> {
    decode_some(v, |_, _| true, f)
}

/// As [`decode_each`], for only the units that `want` (asked of each
/// document and unit in order) says yes to: the positions of the others
/// are stepped over, not decoded.
pub(crate) fn decode_some(
    v: &[u8],
    mut want: impl FnMut(u64, u32) -> bool,
    mut f: impl FnMut(u64, u32, u32, &[u32]),
) -> Result<()> {
    let mut ps = Vec::with_capacity(PIECE);
    let mut at = 0;
    let mut doc: Option<u64> = None;
    while at < v.len() {
        let d = varint(v, &mut at)? as u64;
        let d = match doc {
            Some(prev) => prev
                .checked_add(d)
                .ok_or_else(|| corrupt("shared full-text record has a bad document"))?,
            None => d,
        };
        doc = Some(d);
        let n = varint(v, &mut at)?;
        let mut unit = 0u32;
        for _ in 0..n {
            unit = unit
                .checked_add(varint(v, &mut at)? as u32)
                .ok_or_else(|| corrupt("shared full-text record has a bad unit"))?;
            let words = u32::try_from(varint(v, &mut at)?)
                .map_err(|_| corrupt("shared full-text record has a bad unit length"))?;
            let count = varint(v, &mut at)?;
            if !want(d, unit) {
                skip_varints(v, &mut at, count)?;
                continue;
            }
            ps.clear();
            let mut p = 0u32;
            for _ in 0..count {
                p = p
                    .checked_add(varint(v, &mut at)? as u32)
                    .ok_or_else(|| corrupt("full-text position overflows"))?;
                ps.push(p);
            }
            f(d, unit, words, &ps);
        }
    }
    Ok(())
}

/// The first document of a shared record's value.
pub(crate) fn first_doc(v: &[u8]) -> Result<u64> {
    let mut at = 0;
    Ok(varint(v, &mut at)? as u64)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn round_trip(postings: &[Posting]) -> Vec<(Vec<u8>, Vec<u8>)> {
        let recs = encode(b"prefix", postings);
        let mut got: Vec<Posting> = Vec::new();
        for (k, v) in &recs {
            assert!(v.len() <= RECORD_BYTES);
            assert!(k.starts_with(b"prefix"));
            decode(v, |d, u, w, ps| match got.last_mut() {
                Some((ld, lu, lw, lps)) if *ld == d && *lu == u => {
                    assert_eq!(*lw, w);
                    lps.extend(ps);
                }
                _ => got.push((d, u, w, ps)),
            })
            .unwrap();
        }
        assert_eq!(got, postings);
        // Keys are in order.
        for w in recs.windows(2) {
            assert!(w[0].0 < w[1].0);
        }
        recs
    }

    #[test]
    fn units_not_wanted_are_stepped_over() {
        let postings: Vec<Posting> = (1..300u64)
            .map(|d| (d, (d % 5) as u32, 9, vec![1, 200, 70_000]))
            .collect();
        let recs = round_trip(&postings);
        let mut got = Vec::new();
        for (_, v) in &recs {
            decode_some(
                v,
                |d, u| d % 3 == 0 && u != 4,
                |d, u, w, ps| got.push((d, u, w, ps.to_vec())),
            )
            .unwrap();
        }
        let want: Vec<Posting> = postings
            .into_iter()
            .filter(|p| p.0 % 3 == 0 && p.1 != 4)
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn many_documents_share_records() {
        let postings: Vec<Posting> = (1..2000u64)
            .map(|d| (d * 3, (d % 7) as u32, 6 + (d % 300) as u32, vec![1, 5]))
            .collect();
        let recs = round_trip(&postings);
        assert!(recs.len() < 30, "{} records", recs.len());
        assert_eq!(first_doc(&recs[0].1).unwrap(), 3);
    }

    #[test]
    fn long_units_and_documents_split_across_records() {
        let mut postings: Vec<Posting> = vec![(5, 0, 3000, (0..3000).collect())];
        postings.push((5, 9, 1, vec![7]));
        postings.push((
            1u64 << 40,
            2,
            u32::MAX,
            (0..500).map(|p| p * 1000).collect(),
        ));
        round_trip(&postings);
        round_trip(&[]);
    }
}
