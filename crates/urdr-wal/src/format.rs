//! The on-disk format of the write-ahead log, version 1.
//!
//! The log is a series of segment files of equal size. Each segment starts
//! with one 4096-byte header block; records follow from offset 4096. An LSN
//! is a byte position in the whole log: `segment_index * segment_size +
//! offset_in_segment`. All fields are little-endian.
//!
//! Record frame (48-byte header, then the body, padded to 8 bytes):
//!
//! | Offset | Size | Field |
//! | --- | --- | --- |
//! | 0 | 4 | frame length, header and body, before padding |
//! | 4 | 4 | CRC-32C of bytes 8 to the end of the frame |
//! | 8 | 8 | the record's own LSN |
//! | 16 | 4 | epoch: incremented each time the log is opened |
//! | 20 | 1 | record kind |
//! | 21 | 1 | flags: bit 0 set when runs of zero bytes are left out of the body |
//! | 22 | 2 | reserved, zero |
//! | 24 | 8 | transaction ID (0 for none) |
//! | 32 | 8 | LSN of the previous record of the same transaction (0 for none) |
//! | 40 | 8 | durable LSN when the record was appended |
//!
//! With flag bit 0, the stored body starts with the number of runs of zero
//! bytes left out of it (4), then each run's offset in the full body (4)
//! and length (4), in order; reading puts the runs back. Writers leave out
//! every run of at least [`MIN_ZERO_RUN`] bytes, which mostly drops the
//! empty middle of each logged page image. Earlier logs never set the flag
//! and read as before.

use urdr_io::IO_ALIGN;
use urdr_storage_api::{ChecksumAlgorithm, Lsn};

use crate::{Result, WalError};

/// Format version of segment headers and records.
pub const WAL_FORMAT_VERSION: u16 = 1;

/// Magic bytes at the start of every segment.
pub const SEGMENT_MAGIC: [u8; 8] = *b"URDRWAL\n";

/// Size of the segment header block. Records start at this offset.
pub const SEGMENT_HEADER_SIZE: u64 = IO_ALIGN as u64;

/// Size of a record header.
pub const RECORD_HEADER_SIZE: usize = 48;

/// Flag: the stored body leaves out a run of zero bytes.
pub const FLAG_ZERO_RUN: u8 = 1;

/// The shortest run of zero bytes worth leaving out of a body.
pub const MIN_ZERO_RUN: usize = 64;

/// Records are aligned to this many bytes.
pub const RECORD_ALIGN: usize = 8;

const CRC: ChecksumAlgorithm = ChecksumAlgorithm::Crc32c;

/// What a record means. Kinds below 64 are the log's own; callers (the page
/// store, transactions) use kinds from 64 up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RecordKind(pub u8);

impl RecordKind {
    /// Padding to the end of a segment; the next record starts the next segment.
    pub const SEGMENT_END: RecordKind = RecordKind(1);
    /// A transaction committed. Body is empty.
    pub const COMMIT: RecordKind = RecordKind(2);
    /// A transaction aborted. Body is empty.
    pub const ABORT: RecordKind = RecordKind(3);
    /// A checkpoint. Body is the 8-byte redo start LSN.
    pub const CHECKPOINT: RecordKind = RecordKind(4);
    /// A full image of a page, written on its first change after a
    /// checkpoint. Body is the 8-byte page ID then the page bytes.
    pub const PAGE_IMAGE: RecordKind = RecordKind(5);
    /// The page store allocated a page. Body is the 8-byte page ID.
    pub const PAGE_ALLOC: RecordKind = RecordKind(6);
    /// The page store freed a page. Body is the 8-byte page ID.
    pub const PAGE_FREE: RecordKind = RecordKind(7);
    /// A B+tree put a key into a page. Body: the 8-byte page ID, the
    /// 2-byte key length, the key, then the value.
    pub const BTREE_PUT: RecordKind = RecordKind(8);
    /// A B+tree removed a key from a page. Body: the 8-byte page ID, then
    /// the key.
    pub const BTREE_DEL: RecordKind = RecordKind(9);
    /// A B+tree change that rewrote several pages at once (a split, or the
    /// removal of an empty leaf). Recovery applies it whole or not at all.
    /// Body: for each page, the 8-byte page ID then the page bytes.
    pub const BTREE_PAGES: RecordKind = RecordKind(10);
    /// A B+tree page split, described rather than copied: the page, the new
    /// right page and the parent, how the page was cut and what the parent
    /// gained, and the new right page's bytes. See `urdr_bufmgr::btree`.
    pub const BTREE_SPLIT: RecordKind = RecordKind(11);
    /// The first kind available to callers.
    pub const FIRST_USER: RecordKind = RecordKind(64);
}

/// A record as stored in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Position of the record.
    pub lsn: Lsn,
    /// Epoch the record was written in.
    pub epoch: u32,
    /// What the record means.
    pub kind: RecordKind,
    /// Transaction that wrote it, or 0.
    pub txn: u64,
    /// Previous record of the same transaction, or `Lsn::ZERO`.
    pub prev_lsn: Lsn,
    /// Durable LSN when the record was appended.
    pub durable_before: Lsn,
    /// The record's payload.
    pub body: Vec<u8>,
}

/// Bytes a record with `body_len` stored body bytes occupies, padding
/// included.
pub fn frame_size(body_len: usize) -> usize {
    (RECORD_HEADER_SIZE + body_len).next_multiple_of(RECORD_ALIGN)
}

/// Bytes [`zero_runs`] tests at once: half of [`MIN_ZERO_RUN`], so every
/// run long enough to leave out covers at least one whole block that
/// starts at a multiple of this.
const PROBE: usize = MIN_ZERO_RUN / 2;
const _: () = assert!(PROBE > 0);

/// Whether every byte of `block` is zero, read eight bytes at a time.
fn all_zero(block: &[u8]) -> bool {
    let (words, rest) = block.as_chunks::<8>();
    words.iter().all(|w| u64::from_le_bytes(*w) == 0) && rest.iter().all(|&b| b == 0)
}

/// How many zero bytes `bytes` starts with, read eight bytes at a time.
fn zero_prefix(bytes: &[u8]) -> usize {
    let (words, rest) = bytes.as_chunks::<8>();
    for (i, w) in words.iter().enumerate() {
        let word = u64::from_le_bytes(*w);
        if word != 0 {
            // Little-endian: the lowest set bit is in the first non-zero byte.
            return i * 8 + (word.trailing_zeros() / 8) as usize;
        }
    }
    words.len() * 8 + rest.iter().take_while(|&&b| b == 0).count()
}

/// How many zero bytes `bytes` ends with.
fn zero_suffix(bytes: &[u8]) -> usize {
    bytes.iter().rev().take_while(|&&b| b == 0).count()
}

/// The runs of zero bytes in `body` worth leaving out, as (offset, length)
/// in order: every run of at least [`MIN_ZERO_RUN`] bytes that cannot be
/// made longer.
///
/// Most bodies are short notes without such a run, and a page image has
/// one long one, so this does not look at every byte. A run of 64 or more
/// zero bytes always covers a whole 32-byte block that starts at a multiple
/// of 32, so only those blocks are tested. Around a block of zeros, the
/// run is measured to both ends.
fn zero_runs(body: &[u8]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    // Where the last run of zeros that was measured ends. The zeros of a
    // later run start after it.
    let mut measured = 0;
    let mut at = 0;
    while at + PROBE <= body.len() {
        if !all_zero(&body[at..at + PROBE]) {
            at += PROBE;
            continue;
        }
        let start = at - zero_suffix(&body[measured..at]);
        let end = at + PROBE + zero_prefix(&body[at + PROBE..]);
        if end - start >= MIN_ZERO_RUN {
            runs.push((start, end - start));
        }
        measured = end;
        at = end.next_multiple_of(PROBE);
    }
    runs
}

fn stored_len(body_len: usize, runs: &[(usize, usize)]) -> usize {
    if runs.is_empty() {
        body_len
    } else {
        body_len + 4 + 8 * runs.len() - runs.iter().map(|r| r.1).sum::<usize>()
    }
}

/// Bytes `body` takes when stored: less than its length when long runs of
/// zero bytes are left out.
pub fn stored_body_len(body: &[u8]) -> usize {
    stored_len(body.len(), &zero_runs(body))
}

/// Bytes the record with `body` occupies in the log, padding included.
pub fn record_size(body: &[u8]) -> usize {
    frame_size(stored_body_len(body))
}

/// A record about to be written: its header fields, its body as the
/// caller holds it, and the body's zero runs, found once
/// ([`Frame::new`]) and used both to size the frame and to encode it.
#[derive(Debug)]
pub(crate) struct Frame<'a> {
    pub(crate) lsn: Lsn,
    pub(crate) epoch: u32,
    pub(crate) kind: RecordKind,
    pub(crate) txn: u64,
    pub(crate) prev_lsn: Lsn,
    pub(crate) durable_before: Lsn,
    body: &'a [u8],
    runs: Vec<(usize, usize)>,
}

impl<'a> Frame<'a> {
    /// A frame for `body`, with zeroed header fields for the caller to
    /// fill in.
    pub(crate) fn new(kind: RecordKind, body: &'a [u8]) -> Self {
        Self {
            lsn: Lsn::ZERO,
            epoch: 0,
            kind,
            txn: 0,
            prev_lsn: Lsn::ZERO,
            durable_before: Lsn::ZERO,
            body,
            runs: zero_runs(body),
        }
    }

    /// Bytes the frame occupies in the log, padding included: what
    /// [`record_size`] gives for the body.
    pub(crate) fn size(&self) -> usize {
        frame_size(stored_len(self.body.len(), &self.runs))
    }

    /// Appends the encoded frame to `out`.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        let (body, runs) = (self.body, &self.runs);
        let start = out.len();
        let stored = stored_len(body.len(), runs);
        let len = RECORD_HEADER_SIZE + stored;
        out.reserve(frame_size(stored));
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.extend_from_slice(&[0; 4]); // checksum, filled below
        out.extend_from_slice(&self.lsn.0.to_le_bytes());
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.push(self.kind.0);
        out.push(if runs.is_empty() { 0 } else { FLAG_ZERO_RUN });
        out.extend_from_slice(&[0; 2]);
        out.extend_from_slice(&self.txn.to_le_bytes());
        out.extend_from_slice(&self.prev_lsn.0.to_le_bytes());
        out.extend_from_slice(&self.durable_before.0.to_le_bytes());
        if runs.is_empty() {
            out.extend_from_slice(body);
        } else {
            out.extend_from_slice(&(runs.len() as u32).to_le_bytes());
            for (at, n) in runs {
                out.extend_from_slice(&(*at as u32).to_le_bytes());
                out.extend_from_slice(&(*n as u32).to_le_bytes());
            }
            let mut from = 0;
            for (at, n) in runs {
                out.extend_from_slice(&body[from..*at]);
                from = at + n;
            }
            out.extend_from_slice(&body[from..]);
        }
        let crc = CRC.checksum(&out[start + 8..start + len]);
        out[start + 4..start + 8].copy_from_slice(&crc.to_le_bytes());
        out.resize(start + frame_size(stored), 0);
    }
}

/// Appends the encoded frame of `rec` to `out`.
pub fn encode_record(rec: &Record, out: &mut Vec<u8>) {
    Frame {
        lsn: rec.lsn,
        epoch: rec.epoch,
        txn: rec.txn,
        prev_lsn: rec.prev_lsn,
        durable_before: rec.durable_before,
        ..Frame::new(rec.kind, &rec.body)
    }
    .encode(out);
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[off..off + 4]);
    u32::from_le_bytes(a)
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..off + 8]);
    u64::from_le_bytes(a)
}

/// Decodes the record expected at `lsn` from `bytes` (which start at that
/// position). Returns `None` if no valid record for this position is there:
/// bad length, bad checksum, a different LSN or reserved bits set.
pub fn decode_record(bytes: &[u8], lsn: Lsn) -> Option<Record> {
    decode_frame(bytes, lsn).map(|(r, _)| r)
}

/// Like [`decode_record`], also returning the bytes the record occupies,
/// padding included.
pub fn decode_frame(bytes: &[u8], lsn: Lsn) -> Option<(Record, usize)> {
    if bytes.len() < RECORD_HEADER_SIZE {
        return None;
    }
    let len = u32_at(bytes, 0) as usize;
    if len < RECORD_HEADER_SIZE || len > bytes.len() {
        return None;
    }
    if CRC.checksum(&bytes[8..len]) != u32_at(bytes, 4) {
        return None;
    }
    if u64_at(bytes, 8) != lsn.0
        || bytes[21] & !FLAG_ZERO_RUN != 0
        || bytes[22] != 0
        || bytes[23] != 0
    {
        return None;
    }
    let stored = &bytes[RECORD_HEADER_SIZE..len];
    let body = if bytes[21] & FLAG_ZERO_RUN != 0 {
        let count = u32_at(stored.get(..4)?, 0) as usize;
        let table = stored.get(4..4 + count.checked_mul(8)?)?;
        let mut rest = &stored[4 + 8 * count..];
        let mut b = Vec::new();
        for run in table.chunks(8) {
            let (at, n) = (u32_at(run, 0) as usize, u32_at(run, 4) as usize);
            // Runs are in order and apart; the bytes before each come next.
            let before = at.checked_sub(b.len())?;
            b.extend_from_slice(rest.get(..before)?);
            rest = &rest[before..];
            if n < MIN_ZERO_RUN || b.len() + n > u32::MAX as usize {
                return None;
            }
            b.resize(b.len() + n, 0);
        }
        b.extend_from_slice(rest);
        b
    } else {
        stored.to_vec()
    };
    let record = Record {
        lsn,
        epoch: u32_at(bytes, 16),
        kind: RecordKind(bytes[20]),
        txn: u64_at(bytes, 24),
        prev_lsn: Lsn(u64_at(bytes, 32)),
        durable_before: Lsn(u64_at(bytes, 40)),
        body,
    };
    Some((record, frame_size(len - RECORD_HEADER_SIZE)))
}

/// The header block of a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentHeader {
    /// Database the log belongs to.
    pub database_id: [u8; 16],
    /// Size of every segment of this log.
    pub segment_size: u64,
    /// Index of this segment (its first LSN is `index * segment_size`).
    pub index: u64,
}

impl SegmentHeader {
    /// Encodes the header into a 4096-byte block.
    pub fn encode(&self, block: &mut [u8]) {
        block.fill(0);
        block[0..8].copy_from_slice(&SEGMENT_MAGIC);
        block[8..10].copy_from_slice(&WAL_FORMAT_VERSION.to_le_bytes());
        block[16..32].copy_from_slice(&self.database_id);
        block[32..40].copy_from_slice(&self.segment_size.to_le_bytes());
        block[40..48].copy_from_slice(&self.index.to_le_bytes());
        let crc = CRC.checksum(&block[0..60]);
        block[60..64].copy_from_slice(&crc.to_le_bytes());
    }

    /// Decodes and checks a header block. `name` is used in errors.
    pub fn decode(block: &[u8], name: &str) -> Result<Self> {
        let bad = |reason: &str| WalError::BadSegment {
            name: name.to_string(),
            reason: reason.to_string(),
        };
        if block.len() < 64 || block[0..8] != SEGMENT_MAGIC {
            return Err(bad("bad magic"));
        }
        if CRC.checksum(&block[0..60]) != u32_at(block, 60) {
            return Err(bad("header checksum mismatch"));
        }
        let version = u16::from_le_bytes([block[8], block[9]]);
        if version != WAL_FORMAT_VERSION {
            return Err(bad(&format!("unsupported WAL format version {version}")));
        }
        let mut database_id = [0u8; 16];
        database_id.copy_from_slice(&block[16..32]);
        Ok(Self {
            database_id,
            segment_size: u64_at(block, 32),
            index: u64_at(block, 40),
        })
    }
}

/// File name of segment `index`.
pub fn segment_name(index: u64) -> String {
    format!("wal-{index:016x}")
}

/// Parses a segment file name.
pub fn parse_segment_name(name: &str) -> Option<u64> {
    let hex = name.strip_prefix("wal-")?;
    if hex.len() != 16 {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use super::*;
    use proptest::prelude::*;

    fn record() -> impl Strategy<Value = Record> {
        (
            0u64..1 << 40,
            any::<u32>(),
            any::<u8>(),
            any::<u64>(),
            any::<u64>(),
            any::<u64>(),
            proptest::collection::vec(any::<u8>(), 0..300),
            // Runs of zeros inside the body, as in logged page images.
            proptest::collection::vec((0usize..300, 0usize..400), 0..4),
        )
            .prop_map(|(lsn, epoch, kind, txn, prev, durable, mut body, runs)| {
                for (at, zeros) in runs {
                    let at = at.min(body.len());
                    body.splice(at..at, std::iter::repeat_n(0, zeros));
                }
                (lsn, epoch, kind, txn, prev, durable, body)
            })
            .prop_map(|(lsn, epoch, kind, txn, prev, durable, body)| Record {
                lsn: Lsn(lsn * 8),
                epoch,
                kind: RecordKind(kind),
                txn,
                prev_lsn: Lsn(prev),
                durable_before: Lsn(durable),
                body,
            })
    }

    /// The zero runs of `body` found the plain way, one byte at a time:
    /// what `zero_runs` must give.
    fn zero_runs_byte_by_byte(body: &[u8]) -> Vec<(usize, usize)> {
        let mut runs = Vec::new();
        let mut i = 0;
        while i < body.len() {
            if body[i] != 0 {
                i += 1;
                continue;
            }
            let start = i;
            while i < body.len() && body[i] == 0 {
                i += 1;
            }
            if i - start >= MIN_ZERO_RUN {
                runs.push((start, i - start));
            }
        }
        runs
    }

    /// A body made of stretches of zeros and of other bytes, with lengths
    /// around the sizes the scan works in (8, 32 and 64 bytes).
    fn striped_body() -> impl Strategy<Value = Vec<u8>> {
        let len = prop_oneof![
            0usize..12,
            24usize..40,
            56usize..72,
            90usize..140,
            Just(31),
            Just(32),
            Just(33),
            Just(63),
            Just(64),
            Just(65),
            1000usize..9000,
        ];
        proptest::collection::vec((any::<bool>(), len, 1u8..=255), 0..12).prop_map(|stripes| {
            let mut body = Vec::new();
            for (zeros, len, fill) in stripes {
                body.extend(std::iter::repeat_n(if zeros { 0 } else { fill }, len));
            }
            body
        })
    }

    #[test]
    fn zero_runs_at_the_edges_of_the_scan() {
        // Every length around the 64-byte limit, at every offset in a
        // 32-byte block, with and without bytes before and after.
        for len in 0..200usize {
            for lead in 0..70usize {
                for tail in [0usize, 1, 31, 32, 33] {
                    let mut body = vec![7u8; lead];
                    body.extend(std::iter::repeat_n(0, len));
                    body.extend(std::iter::repeat_n(9, tail));
                    assert_eq!(
                        zero_runs(&body),
                        zero_runs_byte_by_byte(&body),
                        "{lead} bytes, {len} zeros, {tail} bytes"
                    );
                }
            }
        }
        assert_eq!(zero_runs(&[0; 8200]), vec![(0, 8200)]);
        assert_eq!(zero_prefix(&[0, 0, 0, 5, 0, 0, 0, 0, 0]), 3);
        assert_eq!(zero_prefix(&[0; 19]), 19);
        assert_eq!(zero_suffix(&[1, 0, 2, 0, 0]), 2);
    }

    proptest! {
        /// The scan in blocks finds exactly the runs a byte-by-byte scan
        /// finds, so the bytes written to the log are the same.
        #[test]
        fn zero_runs_match_a_byte_by_byte_scan(
            body in striped_body(),
            holes in proptest::collection::vec((any::<usize>(), 1u8..=255), 0..6),
        ) {
            let mut body = body;
            for (at, byte) in holes {
                if !body.is_empty() {
                    let at = at % body.len();
                    body[at] = byte;
                }
            }
            prop_assert_eq!(zero_runs(&body), zero_runs_byte_by_byte(&body));
        }

        /// A frame sized and encoded from one scan, as the log appends it,
        /// is byte for byte what `encode_record` writes, and takes the
        /// space `record_size` says.
        #[test]
        fn a_frame_is_the_encoded_record(rec in record(), body in striped_body()) {
            for body in [rec.body.clone(), body] {
                let rec = Record { body, ..rec.clone() };
                let frame = Frame {
                    lsn: rec.lsn,
                    epoch: rec.epoch,
                    txn: rec.txn,
                    prev_lsn: rec.prev_lsn,
                    durable_before: rec.durable_before,
                    ..Frame::new(rec.kind, &rec.body)
                };
                let (mut a, mut b) = (vec![9], vec![9]);
                frame.encode(&mut a);
                encode_record(&rec, &mut b);
                prop_assert_eq!(&a, &b);
                prop_assert_eq!(frame.size(), record_size(&rec.body));
                prop_assert_eq!(a.len(), 1 + frame.size());
                prop_assert_eq!(decode_frame(&a[1..], rec.lsn), Some((rec.clone(), frame.size())));
            }
        }

        #[test]
        fn records_round_trip(rec in record()) {
            let mut out = vec![1, 2, 3];
            encode_record(&rec, &mut out);
            prop_assert_eq!(out.len(), 3 + record_size(&rec.body));
            prop_assert_eq!(out.len() % RECORD_ALIGN, 3 % RECORD_ALIGN);
            // A long run of zeros is left out.
            let long: Vec<usize> = rec
                .body
                .split(|&b| b != 0)
                .map(<[u8]>::len)
                .filter(|&n| n >= MIN_ZERO_RUN)
                .collect();
            let want = if long.is_empty() {
                rec.body.len()
            } else {
                rec.body.len() + 4 + 8 * long.len() - long.iter().sum::<usize>()
            };
            prop_assert_eq!(stored_body_len(&rec.body), want);
            let decoded = decode_frame(&out[3..], rec.lsn);
            prop_assert_eq!(decoded, Some((rec.clone(), record_size(&rec.body))));
        }

        #[test]
        fn any_flipped_bit_is_detected(rec in record(), bit in any::<usize>()) {
            let mut out = Vec::new();
            encode_record(&rec, &mut out);
            let len = RECORD_HEADER_SIZE + stored_body_len(&rec.body);
            let bit = bit % (len * 8);
            out[bit / 8] ^= 1 << (bit % 8);
            prop_assert_eq!(decode_record(&out, rec.lsn), None);
        }

        #[test]
        fn a_record_is_only_valid_at_its_own_lsn(rec in record(), delta in 1u64..1 << 20) {
            let mut out = Vec::new();
            encode_record(&rec, &mut out);
            prop_assert_eq!(decode_record(&out, Lsn(rec.lsn.0 + delta * 8)), None);
        }
    }

    #[test]
    fn short_or_zeroed_input_is_not_a_record() {
        assert_eq!(decode_record(&[], Lsn(0)), None);
        assert_eq!(decode_record(&[0; 4096], Lsn(0)), None);
        assert_eq!(decode_record(&[0; 4096], Lsn(4096)), None);
    }

    #[test]
    fn segment_headers_round_trip_and_reject_damage() {
        let h = SegmentHeader {
            database_id: [7; 16],
            segment_size: 1 << 26,
            index: 42,
        };
        let mut block = vec![0u8; 4096];
        h.encode(&mut block);
        assert_eq!(&block[0..8], &SEGMENT_MAGIC);
        assert_eq!(SegmentHeader::decode(&block, "x").unwrap(), h);
        for i in 0..64 {
            let mut bad = block.clone();
            bad[i] ^= 0x10;
            assert!(SegmentHeader::decode(&bad, "x").is_err(), "byte {i}");
        }
    }

    #[test]
    fn segment_names_round_trip() {
        for i in [0, 1, 0xabc, u64::MAX] {
            assert_eq!(parse_segment_name(&segment_name(i)), Some(i));
        }
        assert_eq!(segment_name(1), "wal-0000000000000001");
        assert_eq!(parse_segment_name("wal-1"), None);
        assert_eq!(parse_segment_name("wal.ctl"), None);
    }
}
