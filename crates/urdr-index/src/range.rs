//! Declared range indexes (P1-14c, decisions 24 and 51).
//!
//! A declared index picks target nodes with a path (`//entry`) and computes
//! one or more typed key fields for each, each from an XQuery expression
//! evaluated with the target node as context item (`@date`,
//! `substring-before(form, ' ')`). Keys are encoded so that byte order is
//! the order of the typed values, so `entry[@date ge '1850-01-01' and
//! @date lt '1860-01-01']` is one range read.
//!
//! The index layer cannot run XQuery itself (it sits below the language
//! layer), so expressions are evaluated through a [`KeyEvaluator`] that the
//! engine supplies. [`SimpleKeyEvaluator`] covers plain relative paths and
//! is the default until the engine plugs in the full evaluator.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::ops::Bound;
use std::sync::Arc;

use urdr_collation::{Collation, SORT_KEY_VERSION};
use urdr_io::Fs;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::{Database, Snapshot, Txn, VTree, prefix_end};
use urdr_xdm::{AtomicType, AtomicValue, NodeKey, NodeKind, Payload, TreeSource};
use urdr_xsd_types::{NoPrefixes, cast};

use crate::PathId;
use crate::check::{Compared, Records, Tally};
use crate::edit::{DocEdit, Paths};
use crate::path::{
    IndexError, NameTest, NodeTest, PathIndex, Posting, Result, Step, StepAxis, corrupt,
};
use crate::pipeline::{BuildDoc, Pipeline, PipelineFailed};
use crate::sort::{Merged, Sorter};
use crate::value::ValueHit;

/// Most bytes of one string key field; longer values are cut and lookups
/// that touch the cut part report the node as uncertain.
pub const MAX_STRING_KEY: usize = 200;

/// Most key combinations one node may produce (the product of the number
/// of values of each field). More is an error, so a runaway expression
/// cannot flood the index.
pub const MAX_KEYS_PER_NODE: usize = 1024;

/// The type of one key field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyType {
    /// `xs:string`, ordered by the collation (codepoint when `None`).
    String {
        /// Collation URI.
        collation: Option<String>,
    },
    /// `xs:integer`.
    Integer,
    /// `xs:decimal`.
    Decimal,
    /// `xs:double`.
    Double,
    /// `xs:date`; values without a timezone are taken as UTC.
    Date,
    /// `xs:dateTime`; values without a timezone are taken as UTC.
    DateTime,
    /// `xs:boolean`.
    Boolean,
}

impl KeyType {
    fn atomic(&self) -> AtomicType {
        match self {
            Self::String { .. } => AtomicType::String,
            Self::Integer => AtomicType::Integer,
            Self::Decimal => AtomicType::Decimal,
            Self::Double => AtomicType::Double,
            Self::Date => AtomicType::Date,
            Self::DateTime => AtomicType::DateTime,
            Self::Boolean => AtomicType::Boolean,
        }
    }
}

/// One key field: an expression and the type its values are cast to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyField {
    /// XQuery expression, evaluated with the target node as context item.
    pub expr: String,
    /// The key type.
    pub ty: KeyType,
}

/// What a declared range index holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeIndexDef {
    /// Which nodes are indexed, as a path from the document node.
    pub target: Vec<Step>,
    /// The key fields, most significant first (composite when more than
    /// one).
    pub fields: Vec<KeyField>,
}

/// Evaluates key expressions. The engine supplies one backed by the
/// XQuery evaluator; the index layer cannot depend on it directly.
pub trait KeyEvaluator {
    /// Checks that `expr` compiles, when an index is declared.
    fn check(&self, expr: &str) -> std::result::Result<(), String>;

    /// The atomized result of `expr` with `node` of `doc` as context item.
    /// An error makes the store of the document fail.
    fn evaluate(
        &self,
        expr: &str,
        doc: &Arc<StoredDocument>,
        node: NodeKey,
    ) -> std::result::Result<Vec<AtomicValue>, String>;

    /// Whether `expr` reads only the subtree of its context node, so that
    /// it gives the same answer on a document read only in part for that
    /// node ([`read_partial`](urdr_nodestore::NodeStore::read_partial)):
    /// a big document's entries are then made a part at a time
    /// ([`RangeParts`]). `false`, the default, has the document read
    /// whole.
    fn reads_subtree_only(&self, expr: &str) -> bool {
        let _ = expr;
        false
    }

    /// Makes evaluators that give the same answers on other threads, for
    /// index builds that compute keys on helper threads (decision
    /// `parallel-builds`); `None`, the default, keeps every evaluation on
    /// the calling thread.
    fn for_threads(&self) -> Option<EvaluatorFactory> {
        None
    }
}

/// Makes a [`KeyEvaluator`] for a helper thread ([`KeyEvaluator::for_threads`]).
pub type EvaluatorFactory = Arc<dyn Fn() -> Box<dyn KeyEvaluator + Send> + Send + Sync>;

/// Evaluates plain relative paths without the XQuery engine: `.`, child
/// element names, `*`, and a final `@name` or `@*`, joined by `/`, with
/// names in no namespace (`form/orth`, `@date`, `sense/@n`). Results are
/// the string values as `xs:untypedAtomic`, like atomized nodes.
#[derive(Debug, Default, Clone, Copy)]
pub struct SimpleKeyEvaluator;

enum SimpleStep<'a> {
    Child(Option<&'a str>),
    Attribute(Option<&'a str>),
}

fn simple_steps(expr: &str) -> std::result::Result<Vec<SimpleStep<'_>>, String> {
    let expr = expr.trim();
    if expr == "." {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = expr.split('/').map(str::trim).collect();
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let name = |n: &'_ str| -> std::result::Result<(), String> {
            if n.is_empty()
                || n.contains(':')
                || !n
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                return Err(format!(
                    "`{expr}` is not a simple path; key expressions beyond `.`, \
                     names and `@name` need the query engine"
                ));
            }
            Ok(())
        };
        if *p == "." && i == 0 {
            continue;
        }
        if let Some(a) = p.strip_prefix('@') {
            if i + 1 != parts.len() {
                return Err(format!("`{expr}`: an attribute step must come last"));
            }
            if a != "*" {
                name(a)?;
            }
            out.push(SimpleStep::Attribute((a != "*").then_some(a)));
        } else {
            if *p != "*" {
                name(p)?;
            }
            out.push(SimpleStep::Child((*p != "*").then_some(*p)));
        }
    }
    Ok(out)
}

fn local_matches(doc: &StoredDocument, k: NodeKey, want: Option<&str>) -> bool {
    let Some(q) = TreeSource::name(doc, k) else {
        return false;
    };
    q.namespace().is_none_or(str::is_empty) && want.is_none_or(|w| w == q.local_name())
}

impl KeyEvaluator for SimpleKeyEvaluator {
    fn for_threads(&self) -> Option<EvaluatorFactory> {
        Some(Arc::new(|| Box::new(SimpleKeyEvaluator)))
    }

    fn check(&self, expr: &str) -> std::result::Result<(), String> {
        simple_steps(expr).map(|_| ())
    }

    /// Simple paths go only down: to children and attributes.
    fn reads_subtree_only(&self, expr: &str) -> bool {
        simple_steps(expr).is_ok()
    }

    fn evaluate(
        &self,
        expr: &str,
        doc: &Arc<StoredDocument>,
        node: NodeKey,
    ) -> std::result::Result<Vec<AtomicValue>, String> {
        let mut nodes = vec![node];
        for step in simple_steps(expr)? {
            let mut next = Vec::new();
            for n in nodes {
                match step {
                    SimpleStep::Child(want) => {
                        let mut c = doc.first_child(n);
                        while let Some(k) = c {
                            if doc.kind(k) == NodeKind::Element && local_matches(doc, k, want) {
                                next.push(k);
                            }
                            c = doc.next_sibling(k);
                        }
                    }
                    SimpleStep::Attribute(want) => {
                        let mut a = doc.first_attribute(n);
                        while let Some(k) = a {
                            if local_matches(doc, k, want) {
                                next.push(k);
                            }
                            a = doc.next_attribute(k);
                        }
                    }
                }
            }
            nodes = next;
        }
        Ok(nodes
            .into_iter()
            .map(|n| AtomicValue::untyped(doc.string_value(n)))
            .collect())
    }
}

// ---------------------------------------------------------------------------
// Key encoding: byte order equals value order, and every field ends
// unambiguously, so composite keys compare field by field.

/// Appends `v` escaped (`0x00` → `0x00 0xFF`) and terminated (`0x00 0x00`).
fn put_escaped(out: &mut Vec<u8>, v: &[u8]) {
    for &b in v {
        out.push(b);
        if b == 0 {
            out.push(0xFF);
        }
    }
    out.extend_from_slice(&[0, 0]);
}

/// Most significant digits kept in a number key.
const MAX_DIGITS: usize = 100;

/// Appends a number given as its decimal digits `digits` (no sign, may
/// have leading and trailing zeros) times `10^-scale`. Returns `true` when
/// digits beyond [`MAX_DIGITS`] were cut.
fn put_number(out: &mut Vec<u8>, negative: bool, digits: &str, scale: i64) -> bool {
    let trimmed = digits.trim_start_matches('0');
    let mut d = trimmed.trim_end_matches('0');
    if d.is_empty() {
        out.push(0x02);
        return false;
    }
    // Value = 0.d × 10^e.
    let e = trimmed.len() as i64 - scale;
    let e = i32::try_from(e).unwrap_or(if e < 0 { i32::MIN } else { i32::MAX });
    let mut body = Vec::with_capacity(d.len() + 5);
    body.extend_from_slice(&((e as u32) ^ 0x8000_0000).to_be_bytes());
    let cut = d.len() > MAX_DIGITS;
    if cut {
        d = &d[..MAX_DIGITS];
    }
    // Digits as bytes 1..=10 never collide with the terminator 0.
    body.extend(d.bytes().map(|b| b - b'0' + 1));
    body.push(0);
    if negative {
        out.push(0x01);
        out.extend(body.iter().map(|b| !b));
    } else {
        out.push(0x03);
        out.extend_from_slice(&body);
    }
    cut
}

/// Appends a double; `None` for NaN, else whether digits were cut.
fn put_double(out: &mut Vec<u8>, f: f64) -> Option<bool> {
    if f.is_nan() {
        return None;
    }
    if f == f64::INFINITY {
        out.push(0x04);
    } else if f == f64::NEG_INFINITY {
        out.push(0x00);
    } else {
        // Shortest round-trip form, e.g. "1.2345e-5".
        let s = format!("{:e}", f.abs());
        let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let exp: i64 = exp.parse().unwrap_or(0);
        let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
        let digits = format!("{int}{frac}");
        return Some(put_number(out, f < 0.0, &digits, frac.len() as i64 - exp));
    }
    Some(false)
}

/// A field encoder with its collation resolved.
#[derive(Clone)]
struct FieldCodec {
    ty: KeyType,
    collation: Option<Collation>,
}

impl FieldCodec {
    fn new(ty: &KeyType) -> Result<Self> {
        let collation = match ty {
            KeyType::String {
                collation: Some(uri),
            } => Some(
                Collation::from_uri(uri)
                    .map_err(|e| IndexError::Definition(format!("collation {uri}: {e}")))?,
            ),
            _ => None,
        };
        Ok(Self {
            ty: ty.clone(),
            collation,
        })
    }

    /// Appends the key of `v`, or returns `None` when `v` cannot be cast
    /// to the field's type (or is NaN). The flag says the key was cut.
    fn put(&self, out: &mut Vec<u8>, v: &AtomicValue) -> Option<bool> {
        let v = cast(v, self.ty.atomic(), &NoPrefixes).ok()?;
        match (v.payload(), &self.ty) {
            (Payload::String(s), KeyType::String { .. }) => {
                let key = match &self.collation {
                    Some(c) if !c.is_codepoint() => c.sort_key(s),
                    _ => s.as_bytes().to_vec(),
                };
                let cut = key.len() > MAX_STRING_KEY;
                put_escaped(out, &key[..key.len().min(MAX_STRING_KEY)]);
                Some(cut)
            }
            (Payload::Integer(i), _) => {
                let s = i.to_bigint().to_string();
                let (neg, digits) = match s.strip_prefix('-') {
                    Some(d) => (true, d),
                    None => (false, s.as_str()),
                };
                Some(put_number(out, neg, digits, 0))
            }
            (Payload::Decimal(d), _) => {
                let s = d.mantissa().to_bigint().to_string();
                let (neg, digits) = match s.strip_prefix('-') {
                    Some(d) => (true, d),
                    None => (false, s.as_str()),
                };
                Some(put_number(out, neg, digits, i64::from(d.scale())))
            }
            (Payload::Double(f), _) => put_double(out, *f),
            (Payload::DateTime(t), _) => {
                let (secs, nanos) = t.instant(0);
                out.extend_from_slice(&((secs as u64) ^ (1 << 63)).to_be_bytes());
                out.extend_from_slice(&nanos.to_be_bytes());
                Some(false)
            }
            (Payload::Boolean(b), _) => {
                out.push(u8::from(*b));
                Some(false)
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Definition storage format.

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn put_opt(out: &mut Vec<u8>, s: Option<&str>) {
    match s {
        Some(s) => {
            out.push(1);
            put_str(out, s);
        }
        None => out.push(0),
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn u8(&mut self) -> Result<u8> {
        let (&b, rest) = self
            .0
            .split_first()
            .ok_or_else(|| corrupt("short index definition"))?;
        self.0 = rest;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32> {
        if self.0.len() < 4 {
            return Err(corrupt("short index definition"));
        }
        let (a, rest) = self.0.split_at(4);
        self.0 = rest;
        let mut b = [0; 4];
        b.copy_from_slice(a);
        Ok(u32::from_le_bytes(b))
    }
    fn str(&mut self) -> Result<String> {
        let n = self.u32()? as usize;
        if self.0.len() < n {
            return Err(corrupt("short index definition"));
        }
        let (a, rest) = self.0.split_at(n);
        self.0 = rest;
        String::from_utf8(a.to_vec()).map_err(|_| corrupt("index definition is not UTF-8"))
    }
    fn opt(&mut self) -> Result<Option<String>> {
        match self.u8()? {
            0 => Ok(None),
            _ => self.str().map(Some),
        }
    }
}

impl RangeIndexDef {
    /// The stored form of the definition.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![1u8]; // format version
        out.extend_from_slice(&(self.target.len() as u32).to_le_bytes());
        for s in &self.target {
            out.push(match s.axis {
                StepAxis::Child => 0,
                StepAxis::Descendant => 1,
            });
            out.push(match s.kind {
                NodeTest::Element => 0,
                NodeTest::Attribute => 1,
            });
            put_opt(&mut out, s.name.uri.as_deref());
            put_opt(&mut out, s.name.local.as_deref());
        }
        out.extend_from_slice(&(self.fields.len() as u32).to_le_bytes());
        for f in &self.fields {
            put_str(&mut out, &f.expr);
            match &f.ty {
                KeyType::String { collation } => {
                    out.push(0);
                    put_opt(&mut out, collation.as_deref());
                }
                KeyType::Integer => out.push(1),
                KeyType::Decimal => out.push(2),
                KeyType::Double => out.push(3),
                KeyType::Date => out.push(4),
                KeyType::DateTime => out.push(5),
                KeyType::Boolean => out.push(6),
            }
        }
        out
    }

    /// Reads a definition written by [`encode`](Self::encode).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        if r.u8()? != 1 {
            return Err(corrupt("unknown index definition version"));
        }
        let n = r.u32()?;
        let mut target = Vec::new();
        for _ in 0..n {
            let axis = match r.u8()? {
                0 => StepAxis::Child,
                1 => StepAxis::Descendant,
                _ => return Err(corrupt("bad axis in index definition")),
            };
            let kind = match r.u8()? {
                0 => NodeTest::Element,
                1 => NodeTest::Attribute,
                _ => return Err(corrupt("bad node test in index definition")),
            };
            let uri = r.opt()?;
            let local = r.opt()?;
            target.push(Step {
                axis,
                kind,
                name: NameTest { uri, local },
            });
        }
        let n = r.u32()?;
        let mut fields = Vec::new();
        for _ in 0..n {
            let expr = r.str()?;
            let ty = match r.u8()? {
                0 => KeyType::String {
                    collation: r.opt()?,
                },
                1 => KeyType::Integer,
                2 => KeyType::Decimal,
                3 => KeyType::Double,
                4 => KeyType::Date,
                5 => KeyType::DateTime,
                6 => KeyType::Boolean,
                _ => return Err(corrupt("bad key type in index definition")),
            };
            fields.push(KeyField { expr, ty });
        }
        if !r.0.is_empty() {
            return Err(corrupt("trailing bytes in index definition"));
        }
        Ok(Self { target, fields })
    }
}

// ---------------------------------------------------------------------------

const TRUNCATED: u8 = 1;
const SORT_KEY_VERSION_KEY: &[u8] = b"sort-key-version";
/// Version of the entry layout, stored with the sort-key version: entries
/// of another layout are rebuilt when the catalog opens.
const LAYOUT_VERSION: u32 = 2;

/// What `is_current` compares: the sort-key version, then the layout.
fn built_with() -> [u8; 8] {
    let mut v = [0u8; 8];
    v[..4].copy_from_slice(&SORT_KEY_VERSION.to_le_bytes());
    v[4..].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    v
}

/// A summary of one document's entries in one index: how many, and a
/// checksum of their keys that does not depend on their order.
fn summary(entries: &[Entry]) -> [u8; 12] {
    let mut s = Summary::default();
    s.add(entries);
    s.bytes()
}

/// [`summary`] built up a batch of entries at a time.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Summary {
    count: usize,
    sum: u64,
}

impl Summary {
    fn add(&mut self, entries: &[Entry]) {
        for (k, ..) in entries {
            // FNV-1a over the key.
            let mut h = 0xCBF2_9CE4_8422_2325u64;
            for b in k {
                h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01B3);
            }
            self.sum = self.sum.wrapping_add(h);
        }
        self.count += entries.len();
    }

    /// Takes away the entries `other` sums up.
    fn take(&mut self, other: Self) {
        self.count = self.count.saturating_sub(other.count);
        self.sum = self.sum.wrapping_sub(other.sum);
    }

    /// Reads what [`bytes`](Self::bytes) wrote.
    fn read(b: &[u8]) -> Option<Self> {
        let (count, sum) = b.split_first_chunk::<4>()?;
        Some(Self {
            count: u32::from_le_bytes(*count) as usize,
            sum: u64::from_le_bytes(sum.try_into().ok()?),
        })
    }

    fn bytes(self) -> [u8; 12] {
        let mut out = [0u8; 12];
        out[..4].copy_from_slice(&(self.count as u32).to_le_bytes());
        out[4..].copy_from_slice(&self.sum.to_le_bytes());
        out
    }
}

/// The entries of one document in one range index added or removed a
/// part of the document at a time ([`RangeIndex::add_parts`],
/// [`RangeIndex::remove_parts`]): each part is the document as
/// [`read_partial`](urdr_nodestore::NodeStore::read_partial) reads it for
/// a batch of the target's nodes. A key expression that reads only its
/// node's subtree gives the same keys on such a part as on the whole
/// document.
pub struct RangeParts<'a, F: Fs + Clone> {
    ranges: &'a RangeIndex<F>,
    index: &'a RangeIndexHandle,
    doc: u64,
    summary: Summary,
    remove: Option<Removal>,
}

/// What removing a document's entries in parts checks at the end.
struct Removal {
    /// The summary recorded when they were added.
    recorded: Vec<u8>,
    /// Whether a key expression failed on a part.
    failed: bool,
}

impl<F: Fs + Clone> fmt::Debug for RangeParts<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeParts")
            .field("index", &self.index.id)
            .field("doc", &self.doc)
            .field("entries", &self.summary.count)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> RangeParts<'_, F> {
    /// Adds, or removes, the entries of the target's nodes `labels`, in
    /// document order after those of earlier parts, from `part`.
    ///
    /// # Errors
    /// When adding, a key expression that fails on one of the nodes;
    /// storage errors.
    pub async fn push(
        &mut self,
        txn: &Txn<F>,
        eval: &dyn KeyEvaluator,
        part: &Arc<StoredDocument>,
        labels: &[OrdPath],
    ) -> Result<()> {
        if part.doc_id() != self.doc {
            return Err(corrupt("range index part of another document"));
        }
        let entries = match (
            node_entries(self.index, eval, labels.iter().cloned(), part),
            &mut self.remove,
        ) {
            (Ok(e), _) => e,
            (Err(e), None) => return Err(e),
            // As when removing a whole document: a key that fails now
            // means the entries are found by reading the index.
            (Err(_), Some(r)) => {
                r.failed = true;
                return Ok(());
            }
        };
        if self.remove.as_ref().is_some_and(|r| r.failed) {
            return Ok(());
        }
        self.summary.add(&entries);
        let ranges = self.ranges;
        let keys: Vec<&[u8]> = entries.iter().map(|(k, ..)| k.as_slice()).collect();
        ranges.entries.prefetch(txn.database(), &keys).await?;
        for (k, flags, _, label) in &entries {
            if self.remove.is_some() {
                ranges.entries.delete(txn, k).await?;
            } else {
                ranges
                    .entries
                    .put(txn, k, &entry_value(*flags, label)?)
                    .await?;
            }
        }
        Ok(())
    }

    /// Finishes: records the summary of the entries added or, when
    /// removing, checks the entries removed against the one recorded and,
    /// if they differ, removes the document's entries left by reading the
    /// whole index, as [`RangeIndex::remove`] does.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn finish(self, txn: &Txn<F>) -> Result<()> {
        let ranges = self.ranges;
        match self.remove {
            None => {
                if self.summary.count > 0 {
                    ranges
                        .by_doc
                        .put(
                            txn,
                            &RangeIndex::<F>::by_doc_key(self.index.id, self.doc),
                            &self.summary.bytes(),
                        )
                        .await?;
                }
            }
            Some(r) => {
                if r.failed || self.summary.bytes()[..] != r.recorded[..] {
                    ranges
                        .remove_by_reading(txn, self.index.id, self.doc)
                        .await?;
                }
            }
        }
        Ok(())
    }
}

/// A declared index ready for use: its ID, definition and encoders.
#[derive(Clone)]
pub struct RangeIndexHandle {
    id: u64,
    def: RangeIndexDef,
    codecs: Vec<FieldCodec>,
}

impl fmt::Debug for RangeIndexHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeIndexHandle")
            .field("id", &self.id)
            .field("def", &self.def)
            .finish_non_exhaustive()
    }
}

impl RangeIndexHandle {
    /// Prepares index `id` with definition `def`; fails when `def` has no
    /// fields or names an unknown collation.
    pub fn new(id: u64, def: RangeIndexDef) -> Result<Self> {
        if def.fields.is_empty() {
            return Err(IndexError::Definition("an index needs a key field".into()));
        }
        if def.target.is_empty() {
            return Err(IndexError::Definition(
                "an index needs a target path".into(),
            ));
        }
        let codecs = def
            .fields
            .iter()
            .map(|f| FieldCodec::new(&f.ty))
            .collect::<Result<_>>()?;
        Ok(Self { id, def, codecs })
    }

    /// The index ID.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The definition.
    pub fn def(&self) -> &RangeIndexDef {
        &self.def
    }

    /// Encodes the bound values for the first `values.len()` fields; the
    /// flag says some value was cut. Fails when a value does not cast.
    fn bound(&self, values: &[AtomicValue]) -> Result<(Vec<u8>, bool)> {
        if values.len() > self.codecs.len() {
            return Err(IndexError::Definition(format!(
                "{} bound values for {} key fields",
                values.len(),
                self.codecs.len()
            )));
        }
        let mut k = self.id.to_be_bytes().to_vec();
        let mut cut = false;
        for (c, v) in self.codecs.iter().zip(values) {
            cut |= c.put(&mut k, v).ok_or_else(|| {
                IndexError::Definition(format!("bound value {v:?} is not a {:?}", c.ty))
            })?;
        }
        Ok((k, cut))
    }
}

/// The declared range indexes of one database, in one versioned tree.
pub struct RangeIndex<F: Fs + Clone> {
    db: Database<F>,
    entries: VTree,
    /// Index ID, document ID, then the entry key: finds a document's
    /// entries for removal without evaluating its keys again.
    by_doc: VTree,
    meta: VTree,
}

impl<F: Fs + Clone> fmt::Debug for RangeIndex<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeIndex").finish_non_exhaustive()
    }
}

/// One entry: key, flags and the node.
type Entry = (Vec<u8>, u8, u64, OrdPath);

impl<F: Fs + Clone> RangeIndex<F> {
    /// The range indexes of `db`, creating their trees on first use.
    pub async fn open(db: &Database<F>) -> Result<Self> {
        Ok(Self {
            db: db.clone(),
            entries: VTree::named(db, "idx.range").await?,
            by_doc: VTree::named(db, "idx.range.docs").await?,
            meta: VTree::named(db, "idx.range.meta").await?,
        })
    }

    /// Whether collated string keys visible in `snapshot` were built with
    /// the current [`SORT_KEY_VERSION`]. When not, the caller clears and
    /// rebuilds every index, then calls [`mark_current`](Self::mark_current).
    pub async fn is_current(&self, snapshot: &Snapshot) -> Result<bool> {
        let v = self
            .meta
            .get(&self.db, snapshot, SORT_KEY_VERSION_KEY)
            .await?;
        Ok(v.as_deref() == Some(&built_with()[..]))
    }

    /// Records in `txn` that the entries match the current sort keys.
    pub async fn mark_current(&self, txn: &Txn<F>) -> Result<()> {
        self.meta
            .put(txn, SORT_KEY_VERSION_KEY, &built_with())
            .await?;
        Ok(())
    }

    /// Checks a definition before it is stored: the target, the
    /// collations and that every expression compiles.
    pub fn check(def: &RangeIndexDef, eval: &dyn KeyEvaluator) -> Result<()> {
        RangeIndexHandle::new(0, def.clone())?;
        for f in &def.fields {
            eval.check(&f.expr)
                .map_err(|e| IndexError::Definition(format!("key `{}`: {e}", f.expr)))?;
        }
        Ok(())
    }

    async fn entries_of(
        &self,
        index: &RangeIndexHandle,
        eval: &dyn KeyEvaluator,
        paths: &PathIndex<F>,
        doc: &Arc<StoredDocument>,
    ) -> Result<Vec<Entry>> {
        let targets: HashSet<PathId> = paths.match_paths(&index.def.target).into_iter().collect();
        entries_with(index, eval, &targets, &paths.postings_of(doc).await?, doc)
    }
}

/// The entries of `doc` in `index`, given the IDs of the paths its target
/// matches and the document's postings.
fn entries_with(
    index: &RangeIndexHandle,
    eval: &dyn KeyEvaluator,
    targets: &HashSet<PathId>,
    postings: &[(PathId, OrdPath)],
    doc: &Arc<StoredDocument>,
) -> Result<Vec<Entry>> {
    let labels = postings
        .iter()
        .filter(|(path, _)| targets.contains(path))
        .map(|(_, label)| label.clone());
    node_entries(index, eval, labels, doc)
}

/// Finds the entries documents make in one range index, without storage:
/// the index and the paths its target matches. A build that reads each
/// document once for several indexes (decision `bulk-import`) hands one
/// to its helper threads for each range index.
#[derive(Debug, Clone)]
pub struct RangeKeys {
    index: RangeIndexHandle,
    targets: HashSet<PathId>,
}

impl RangeKeys {
    /// For `index`, with the paths its target matches in `paths` now: take
    /// it after the snapshot the documents are read from, so it knows
    /// every path they use.
    pub fn new<F: Fs + Clone>(index: &RangeIndexHandle, paths: &PathIndex<F>) -> Self {
        Self {
            index: index.clone(),
            targets: paths.match_paths(&index.def.target).into_iter().collect(),
        }
    }

    /// The ID of the index.
    pub fn index(&self) -> u64 {
        self.index.id
    }

    /// The entries of `doc`, given the path of each of its elements and
    /// attributes in document order
    /// ([`PathTable::postings_of`](crate::PathTable::postings_of)), with
    /// its keys computed by `eval`.
    ///
    /// # Errors
    /// A key expression that fails on one of the document's nodes.
    pub fn entries(
        &self,
        eval: &dyn KeyEvaluator,
        postings: &[(PathId, OrdPath)],
        doc: &Arc<StoredDocument>,
    ) -> Result<RangeEntries> {
        Ok(RangeEntries {
            index: self.index.id,
            doc: doc.doc_id(),
            entries: entries_with(&self.index, eval, &self.targets, postings, doc)?,
        })
    }
}

/// The entries of one document in one range index
/// ([`RangeKeys::entries`]), for [`RangeRebuild::push`].
pub struct RangeEntries {
    index: u64,
    doc: u64,
    entries: Vec<Entry>,
}

impl fmt::Debug for RangeEntries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeEntries")
            .field("index", &self.index)
            .field("doc", &self.doc)
            .field("entries", &self.entries.len())
            .finish()
    }
}

/// What a check counts a document's summary as, besides its entries.
const SUMMARY: &[u8] = b"summary";

impl RangeEntries {
    /// The ID of the index.
    pub fn index(&self) -> u64 {
        self.index
    }

    /// The entries and the document's summary counted for a check
    /// ([`crate::check`]).
    ///
    /// # Errors
    /// A label too long to index.
    pub fn tally(&self) -> Result<Tally> {
        let mut t = Tally::default();
        for (k, flags, _, label) in &self.entries {
            t.add(&[k, &entry_value(*flags, label)?]);
        }
        if !self.entries.is_empty() {
            t.add(&[SUMMARY, &summary(&self.entries)]);
        }
        Ok(t)
    }
}

/// Tallies the stored records of the range indexes for a check
/// ([`crate::check`]).
#[derive(Debug, Default)]
pub struct StoredRanges;

impl StoredRanges {
    /// Tallies records of the entries ([`RangeIndex::stored`]).
    pub fn take(&mut self, records: &Records, into: &mut Compared) {
        for (k, v) in records {
            let index = first_number(k).unwrap_or_default();
            match decode_entry(k, v) {
                Ok((_, doc, _)) => {
                    let mut t = Tally::default();
                    t.add(&[k, v]);
                    into.found(index, doc, t);
                }
                Err(e) => into.damage(index, None, e.to_string()),
            }
        }
    }

    /// Tallies records of the documents' summaries
    /// ([`RangeIndex::stored_summaries`]).
    pub fn take_summaries(&mut self, records: &Records, into: &mut Compared) {
        for (k, v) in records {
            match (first_number(k), k.get(8..).and_then(first_number)) {
                (Some(index), Some(doc)) if k.len() == 16 => {
                    let mut t = Tally::default();
                    t.add(&[SUMMARY, v]);
                    into.found(index, doc, t);
                }
                (index, _) => into.damage(
                    index.unwrap_or_default(),
                    None,
                    "range index summary key is not 16 bytes".into(),
                ),
            }
        }
    }
}

/// The big-endian number at the start of `k`.
fn first_number(k: &[u8]) -> Option<u64> {
    let b = <[u8; 8]>::try_from(k.get(..8)?).ok()?;
    Some(u64::from_be_bytes(b))
}

/// The entries of the nodes `labels` of `doc` in `index`, sorted.
fn node_entries(
    index: &RangeIndexHandle,
    eval: &dyn KeyEvaluator,
    labels: impl IntoIterator<Item = OrdPath>,
    doc: &Arc<StoredDocument>,
) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    for label in labels {
        let node = doc
            .find(&label)
            .ok_or_else(|| corrupt(format!("node {label} vanished")))?;
        // Each field's encoded values; the node is indexed under every
        // combination.
        let mut keys: Vec<(Vec<u8>, bool)> = vec![(index.id.to_be_bytes().to_vec(), false)];
        for (f, codec) in index.def.fields.iter().zip(&index.codecs) {
            let values = eval.evaluate(&f.expr, doc, node).map_err(|e| {
                IndexError::Evaluation(format!("key `{}` on node {label}: {e}", f.expr))
            })?;
            let mut encoded = Vec::new();
            for v in &values {
                let mut b = Vec::new();
                if let Some(cut) = codec.put(&mut b, v) {
                    encoded.push((b, cut));
                }
            }
            encoded.sort();
            encoded.dedup();
            if keys.len().saturating_mul(encoded.len()) > MAX_KEYS_PER_NODE {
                return Err(IndexError::Evaluation(format!(
                    "node {label} has more than {MAX_KEYS_PER_NODE} keys"
                )));
            }
            keys = keys
                .iter()
                .flat_map(|(k, c)| {
                    encoded.iter().map(move |(e, ec)| {
                        let mut k = k.clone();
                        k.extend_from_slice(e);
                        (k, *c || *ec)
                    })
                })
                .collect();
        }
        for (mut k, cut) in keys {
            k.extend_from_slice(&doc.doc_id().to_be_bytes());
            k.extend_from_slice(label.as_bytes());
            out.push((
                k,
                if cut { TRUNCATED } else { 0 },
                doc.doc_id(),
                label.clone(),
            ));
        }
    }
    out.sort();
    Ok(out)
}

/// An entry's value: its flags and the length of the label that ends
/// its key.
fn entry_value(flags: u8, label: &OrdPath) -> Result<Vec<u8>> {
    let len = u16::try_from(label.as_bytes().len())
        .map_err(|_| IndexError::Evaluation(format!("label {label} is too long to index")))?;
    let mut v = vec![flags];
    v.extend_from_slice(&len.to_le_bytes());
    Ok(v)
}

/// The flags, document and label of an entry.
fn decode_entry(k: &[u8], v: &[u8]) -> Result<(u8, u64, OrdPath)> {
    let [flags, a, b] = v[..] else {
        return Err(corrupt("range index entry value is not 3 bytes"));
    };
    let tail = 8 + usize::from(u16::from_le_bytes([a, b]));
    if k.len() < tail + 8 {
        return Err(corrupt("short range index key"));
    }
    let at = k.len() - tail;
    let mut d = [0u8; 8];
    d.copy_from_slice(&k[at..at + 8]);
    let label = OrdPath::from_bytes(&k[at + 8..])
        .map_err(|e| corrupt(format!("bad label in range index: {e}")))?;
    Ok((flags, u64::from_be_bytes(d), label))
}

impl<F: Fs + Clone> RangeIndex<F> {
    /// The first `limit` entries of all range indexes with a key at or
    /// after `from`, as stored, for a check ([`StoredRanges::take`]).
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

    /// The same of the documents' summaries
    /// ([`StoredRanges::take_summaries`]).
    ///
    /// # Errors
    /// Storage errors.
    pub async fn stored_summaries(
        &self,
        snapshot: &Snapshot,
        from: &[u8],
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .by_doc
            .range_limit(&self.db, snapshot, from, None, limit)
            .await?)
    }

    /// Adds the entries of `doc` to `index` in `txn`. Fails when a key
    /// expression fails on one of its nodes.
    pub async fn add(
        &self,
        txn: &Txn<F>,
        index: &RangeIndexHandle,
        eval: &dyn KeyEvaluator,
        paths: &PathIndex<F>,
        doc: &Arc<StoredDocument>,
    ) -> Result<()> {
        let entries = self.entries_of(index, eval, paths, doc).await?;
        if entries.is_empty() {
            return Ok(());
        }
        let keys: Vec<&[u8]> = entries.iter().map(|(k, ..)| k.as_slice()).collect();
        self.entries.prefetch(txn.database(), &keys).await?;
        for (k, flags, _, label) in &entries {
            self.entries
                .put(txn, k, &entry_value(*flags, label)?)
                .await?;
        }
        self.by_doc
            .put(
                txn,
                &Self::by_doc_key(index.id, doc.doc_id()),
                &summary(&entries),
            )
            .await?;
        Ok(())
    }

    /// Starts adding many documents to `index` at once, such as all of a
    /// collection's when the index is declared or after a bulk import
    /// (decision `bulk-import`). Unlike [`add`](Self::add), which writes
    /// each document's entries where their keys fall, all over the index,
    /// a build sorts the entries first, in memory up to about `memory`
    /// bytes and in run files in the database directory beyond that, and
    /// writes them in key order, so each page of the index is filled
    /// once. See [`RangeBuild`].
    ///
    /// The run files are those of a value index rebuild: run one at a
    /// time.
    ///
    /// # Errors
    /// Storage errors removing the runs an earlier sort left.
    pub async fn build<'a>(
        &'a self,
        index: &'a RangeIndexHandle,
        memory: usize,
    ) -> Result<RangeBuild<'a, F>> {
        let sorter = Sorter::new(self.db.fs().clone(), self.db.dir(), memory).await?;
        Ok(RangeBuild {
            ranges: self,
            index,
            sorter,
            last_doc: None,
            threads: crate::pipeline::default_threads(),
            pipeline: None,
        })
    }

    /// Starts replacing every entry of the indexes `indexes` in place
    /// (decision `bulk-import`), for a build that reads each document once
    /// for several indexes: the documents' entries, found elsewhere
    /// ([`RangeKeys::entries`]), are pushed into the returned
    /// [`RangeRebuild`], which sorts them, in memory up to about `memory`
    /// bytes and in run files of its own beyond that, so it can run beside
    /// a value index rebuild. [`RangeRebuild::finish`] writes them page by
    /// page.
    ///
    /// Remove the indexes' per-document summaries first
    /// ([`clear_documents`](Self::clear_documents)): each push writes the
    /// document's new one.
    ///
    /// # Errors
    /// Storage errors removing the runs an earlier sort left.
    pub async fn rebuild(
        &self,
        indexes: impl IntoIterator<Item = u64>,
        memory: usize,
    ) -> Result<RangeRebuild<'_, F>> {
        let sorter = Sorter::named(self.db.fs().clone(), self.db.dir(), "ranges", memory).await?;
        Ok(RangeRebuild {
            ranges: self,
            indexes: indexes.into_iter().collect(),
            sorter,
        })
    }

    fn by_doc_key(index: u64, doc: u64) -> [u8; 16] {
        let mut k = [0u8; 16];
        k[..8].copy_from_slice(&index.to_be_bytes());
        k[8..].copy_from_slice(&doc.to_be_bytes());
        k
    }

    /// Removes the entries of `doc` from `index` in `txn` (decision `range-index-removal`).
    /// It computes them again from the document and checks them against
    /// the count and checksum recorded when they were added. If they
    /// differ (a key expression that answers differently now, such as one
    /// reading the clock), it finds the document's entries by reading the
    /// whole index instead, so none is left behind.
    pub async fn remove(
        &self,
        txn: &Txn<F>,
        index: &RangeIndexHandle,
        eval: &dyn KeyEvaluator,
        paths: &PathIndex<F>,
        doc: &Arc<StoredDocument>,
    ) -> Result<()> {
        let key = Self::by_doc_key(index.id, doc.doc_id());
        let Some(recorded) = self.by_doc.get(&self.db, txn.snapshot(), &key).await? else {
            return Ok(());
        };
        self.by_doc.delete(txn, &key).await?;
        let entries = match self.entries_of(index, eval, paths, doc).await {
            Ok(e) if summary(&e)[..] == recorded[..] => Some(e),
            _ => None,
        };
        match entries {
            Some(entries) => {
                let keys: Vec<&[u8]> = entries.iter().map(|(k, ..)| k.as_slice()).collect();
                self.entries.prefetch(txn.database(), &keys).await?;
                for (k, ..) in &entries {
                    self.entries.delete(txn, k).await?;
                }
            }
            None => {
                self.remove_by_reading(txn, index.id, doc.doc_id()).await?;
            }
        }
        Ok(())
    }

    /// Changes the entries of a document in `index` in `txn` to those of
    /// its new version. When every key reads only its node's subtree
    /// ([`KeyEvaluator::reads_subtree_only`]), only the keys of nodes with
    /// a change in their subtree are worked out, for both versions;
    /// otherwise all are. Only entries that differ are written. Entries
    /// that are not as the summary says are found as
    /// [`remove`](Self::remove) finds them. The path index must have the
    /// new version's paths already ([`PathIndex::edit`]).
    ///
    /// Returns `false` when that takes all of the new version and `edit`
    /// has only parts of it: [`redo`](Self::redo) then has to follow.
    ///
    /// # Errors
    /// A key expression that fails on a node of the new version; storage
    /// errors.
    pub async fn edit(
        &self,
        txn: &Txn<F>,
        index: &RangeIndexHandle,
        eval: &dyn KeyEvaluator,
        paths: &PathIndex<F>,
        edit: &DocEdit,
    ) -> Result<bool> {
        let key = Self::by_doc_key(index.id, edit.new.doc_id());
        let recorded = self.by_doc.get(&self.db, txn.snapshot(), &key).await?;
        let recorded = match &recorded {
            None => Some(Summary::default()),
            Some(v) => Summary::read(v),
        };
        let below = !edit.namespaces
            && index
                .def
                .fields
                .iter()
                .all(|f| eval.reads_subtree_only(&f.expr));
        let (old, new) = if below {
            let targets = paths.match_paths(&index.def.target);
            (
                self.near(index, eval, paths, &targets, edit, &edit.old)
                    .await,
                self.near(index, eval, paths, &targets, edit, &edit.new)
                    .await?,
            )
        } else {
            (
                self.entries_of(index, eval, paths, &edit.old).await,
                self.entries_of(index, eval, paths, &edit.new).await?,
            )
        };
        let mut now = recorded;
        let mut gone = true;
        if let (Some(s), Ok(old)) = (&mut now, &old) {
            let whole = *s;
            let mut part = Summary::default();
            part.add(old);
            gone = if below {
                whole.count >= part.count
            } else {
                whole == part
            };
            s.take(part);
            s.add(&new);
            if gone {
                gone = self.write_differences(txn, old, &new).await?;
            }
        }
        match (now, old) {
            (Some(s), Ok(_)) if gone => {
                if s.count == 0 {
                    self.by_doc.delete(txn, &key).await?;
                } else if Some(s) != recorded {
                    self.by_doc.put(txn, &key, &s.bytes()).await?;
                }
                Ok(true)
            }
            // The entries are not what the keys say now.
            _ if edit.new.is_partial() => Ok(false),
            _ => {
                self.redo(txn, index, eval, paths, &edit.new).await?;
                Ok(true)
            }
        }
    }

    /// Removes every entry of `doc` in `index`, whatever it says, and adds
    /// those of `doc` as it is now, which must be all of it.
    ///
    /// # Errors
    /// As for [`add`](Self::add).
    pub async fn redo(
        &self,
        txn: &Txn<F>,
        index: &RangeIndexHandle,
        eval: &dyn KeyEvaluator,
        paths: &PathIndex<F>,
        doc: &Arc<StoredDocument>,
    ) -> Result<()> {
        self.remove_by_reading(txn, index.id, doc.doc_id()).await?;
        let key = Self::by_doc_key(index.id, doc.doc_id());
        self.by_doc.delete(txn, &key).await?;
        self.add(txn, index, eval, paths, doc).await
    }

    /// The entries of the nodes of `doc`, a version of `edit`'s document,
    /// that have a change in their subtree and are on a path of `targets`.
    async fn near(
        &self,
        index: &RangeIndexHandle,
        eval: &dyn KeyEvaluator,
        paths: &PathIndex<F>,
        targets: &[PathId],
        edit: &DocEdit,
        doc: &Arc<StoredDocument>,
    ) -> Result<Vec<Entry>> {
        let mut at = Paths::new(paths, doc);
        let mut labels = Vec::new();
        for label in &edit.around {
            if at.of(label).await?.is_some_and(|p| targets.contains(&p)) {
                labels.push(label.clone());
            }
        }
        node_entries(index, eval, labels, doc)
    }

    /// Makes entries `old` into `new`, both sorted: whether every one of
    /// `old` was there.
    async fn write_differences(&self, txn: &Txn<F>, old: &[Entry], new: &[Entry]) -> Result<bool> {
        let same = |a: &[Entry], e: &Entry| a.binary_search(e).is_ok();
        for e in old.iter().filter(|e| !same(new, e)) {
            if !self.entries.delete(txn, &e.0).await? {
                return Ok(false);
            }
        }
        for e in new.iter().filter(|e| !same(old, e)) {
            let v = entry_value(e.1, &e.3)?;
            self.entries.put(txn, &e.0, &v).await?;
        }
        Ok(true)
    }

    /// Removes the entries of document `doc` in index `index` by reading
    /// all of the index.
    async fn remove_by_reading(&self, txn: &Txn<F>, index: u64, doc: u64) -> Result<()> {
        let entries = self
            .entries
            .prefix(&self.db, txn.snapshot(), &index.to_be_bytes())
            .await?;
        for (k, v) in entries {
            if decode_entry(&k, &v)?.1 == doc {
                self.entries.delete(txn, &k).await?;
            }
        }
        Ok(())
    }

    /// Starts adding the entries of document `doc` to `index` a part of
    /// the document at a time ([`RangeParts`]), for a document too big to
    /// read whole. Only for an index whose key expressions read only the
    /// target's subtree ([`KeyEvaluator::reads_subtree_only`]).
    pub fn add_parts<'a>(&'a self, index: &'a RangeIndexHandle, doc: u64) -> RangeParts<'a, F> {
        RangeParts {
            ranges: self,
            index,
            doc,
            summary: Summary::default(),
            remove: None,
        }
    }

    /// Starts removing the entries of document `doc` from `index` a part
    /// of the document at a time, as [`remove`](Self::remove) does, or
    /// `None` when the document has no entries there.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn remove_parts<'a>(
        &'a self,
        txn: &Txn<F>,
        index: &'a RangeIndexHandle,
        doc: u64,
    ) -> Result<Option<RangeParts<'a, F>>> {
        let key = Self::by_doc_key(index.id, doc);
        let Some(recorded) = self.by_doc.get(&self.db, txn.snapshot(), &key).await? else {
            return Ok(None);
        };
        self.by_doc.delete(txn, &key).await?;
        Ok(Some(RangeParts {
            ranges: self,
            index,
            doc,
            summary: Summary::default(),
            remove: Some(Removal {
                recorded,
                failed: false,
            }),
        }))
    }

    /// Deletes every entry of `index` in `txn`.
    /// Removes the per-document summaries of `index` in `txn`, leaving
    /// its entries, for a build that replaces those in place
    /// ([`RangeRebuild`]).
    pub async fn clear_documents(&self, txn: &Txn<F>, index: u64) -> Result<()> {
        let prefix = index.to_be_bytes();
        for (k, _) in self
            .by_doc
            .prefix(&self.db, txn.snapshot(), &prefix)
            .await?
        {
            self.by_doc.delete(txn, &k).await?;
        }
        Ok(())
    }

    pub async fn clear(&self, txn: &Txn<F>, index: u64) -> Result<()> {
        let prefix = index.to_be_bytes();
        for tree in [&self.entries, &self.by_doc] {
            for (k, _) in tree.prefix(&self.db, txn.snapshot(), &prefix).await? {
                tree.delete(txn, &k).await?;
            }
        }
        Ok(())
    }

    /// Nodes whose key lies between `lower` and `upper`. Each bound gives
    /// values for the first fields (fewer than all is a prefix bound);
    /// values are cast to the field types, so strings like `"1850-01-01"`
    /// work for a date field. Hits are sorted by document and document
    /// order, each node once.
    pub async fn range(
        &self,
        snapshot: &Snapshot,
        index: &RangeIndexHandle,
        lower: Bound<&[AtomicValue]>,
        upper: Bound<&[AtomicValue]>,
        doc: Option<u64>,
    ) -> Result<Vec<ValueHit>> {
        let mut hits = self
            .scan(snapshot, index, lower, upper, doc, usize::MAX)
            .await?;
        hits.sort();
        Ok(hits)
    }

    /// The first `limit` nodes in key order (the index's sort order, for
    /// example Czech collation order) whose key lies between `lower` and
    /// `upper`, each node once: "top 50 headwords starting with `vš`".
    /// Reads only as much of the index as it needs.
    pub async fn first(
        &self,
        snapshot: &Snapshot,
        index: &RangeIndexHandle,
        lower: Bound<&[AtomicValue]>,
        upper: Bound<&[AtomicValue]>,
        doc: Option<u64>,
        limit: usize,
    ) -> Result<Vec<ValueHit>> {
        self.scan(snapshot, index, lower, upper, doc, limit).await
    }

    /// Hits in key order, at most `limit` distinct nodes.
    async fn scan(
        &self,
        snapshot: &Snapshot,
        index: &RangeIndexHandle,
        lower: Bound<&[AtomicValue]>,
        upper: Bound<&[AtomicValue]>,
        doc: Option<u64>,
        limit: usize,
    ) -> Result<Vec<ValueHit>> {
        let id = index.id.to_be_bytes().to_vec();
        let lo = match lower {
            Bound::Included(v) | Bound::Excluded(v) => Some(index.bound(v)?),
            Bound::Unbounded => None,
        };
        let hi = match upper {
            Bound::Included(v) | Bound::Excluded(v) => Some(index.bound(v)?),
            Bound::Unbounded => None,
        };
        let lo_excl = matches!(lower, Bound::Excluded(_));
        let hi_excl = matches!(upper, Bound::Excluded(_));
        let mut from = lo.as_ref().map_or(id.clone(), |(k, _)| k.clone());
        let to = match &hi {
            Some((k, _)) => prefix_end(k),
            None => prefix_end(&id),
        };
        let mut out: Vec<ValueHit> = Vec::new();
        // Position of each node in `out`.
        let mut seen: BTreeMap<Posting, usize> = BTreeMap::new();
        loop {
            let want = if limit == usize::MAX {
                usize::MAX
            } else {
                (limit - out.len()).max(16)
            };
            let entries = if want == usize::MAX {
                self.entries
                    .range(&self.db, snapshot, &from, to.as_deref())
                    .await?
            } else {
                self.entries
                    .range_limit(&self.db, snapshot, &from, to.as_deref(), want)
                    .await?
            };
            let exhausted = want == usize::MAX || entries.len() < want;
            for (k, v) in &entries {
                let (flags, d, label) = decode_entry(k, v)?;
                if doc.is_some_and(|x| x != d) {
                    continue;
                }
                // A key equal to a bound on the bound's fields is exact
                // only when neither side was cut.
                let mut certain = true;
                let mut excluded = false;
                let entry_cut = flags & TRUNCATED != 0;
                for (b, excl) in [(&lo, lo_excl), (&hi, hi_excl)] {
                    if let Some((bk, bcut)) = b {
                        if k.starts_with(bk) {
                            if entry_cut || *bcut {
                                certain = false;
                            } else if excl {
                                excluded = true;
                            }
                        }
                    }
                }
                if excluded {
                    continue;
                }
                let p = Posting { doc: d, label };
                match seen.get(&p) {
                    Some(&i) => out[i].certain |= certain,
                    None => {
                        if out.len() == limit {
                            return Ok(out);
                        }
                        seen.insert(p.clone(), out.len());
                        out.push(ValueHit {
                            posting: p,
                            certain,
                        });
                    }
                }
            }
            if exhausted {
                return Ok(out);
            }
            if let Some((k, _)) = entries.last() {
                from = k.clone();
                from.push(0);
            }
        }
    }
}

/// A build of a range index over many documents, started with
/// [`RangeIndex::build`]. Documents go in with [`add`](Self::add), in
/// increasing ID order; their entries are written in key order at the
/// end, by [`finish`](Self::finish) in a transaction. The index holds the
/// same entries as if each document had been added with
/// [`RangeIndex::add`]. A build after a bulk import, which replaces the
/// entries in place, uses [`RangeRebuild`].
///
/// When the key evaluator offers evaluators for other threads
/// ([`KeyEvaluator::for_threads`]), helper threads decode each document
/// and compute its keys while the next documents are read (decision
/// `parallel-builds`); the entries come back a fixed number of documents
/// later whatever the number of threads, so the build reads and writes
/// the same storage in the same order.
pub struct RangeBuild<'a, F: Fs + Clone> {
    ranges: &'a RangeIndex<F>,
    index: &'a RangeIndexHandle,
    sorter: Sorter<F>,
    last_doc: Option<u64>,
    threads: usize,
    pipeline: Option<KeyPipeline>,
}

/// A helper thread's evaluator, made on first use.
type ThreadEvaluator = Option<Box<dyn KeyEvaluator + Send>>;

/// Documents in, each document's ID and entries out.
type KeyPipeline = Pipeline<ThreadEvaluator, BuildDoc, Result<(u64, Vec<Entry>)>>;

/// Documents a build has on helper threads at once.
const IN_FLIGHT: usize = 16;

impl<F: Fs + Clone> fmt::Debug for RangeBuild<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeBuild")
            .field("index", &self.index.id)
            .field("last_doc", &self.last_doc)
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

impl<'a, F: Fs + Clone> RangeBuild<'a, F> {
    /// The same build computing keys on up to `threads` threads, its
    /// caller's included: with one, all on the calling thread. By default
    /// as many as the machine runs at once, up to 8. The index is the
    /// same whatever the number.
    #[must_use]
    pub fn threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// Adds `doc`, read from a snapshot no older than the one `paths` was
    /// last brought up to date in: its entries are computed, now or on a
    /// helper thread, and its summary is written in `txn`, possibly in a
    /// later call. The entries are written at the end. Fails when a key
    /// expression fails on one of its nodes, or when documents come out
    /// of ID order; errors of an earlier document may come from a later
    /// call.
    pub async fn add(
        &mut self,
        txn: &Txn<F>,
        eval: &dyn KeyEvaluator,
        paths: &PathIndex<F>,
        doc: impl Into<BuildDoc>,
    ) -> Result<()> {
        let doc = doc.into();
        let id = doc.doc_id();
        if self.last_doc.is_some_and(|d| d >= id) {
            return Err(corrupt(
                "documents added to a range index build out of order",
            ));
        }
        self.last_doc = Some(id);
        if self.pipeline.is_none() {
            if let Some(factory) = eval.for_threads() {
                // Taken after the snapshot, so it knows every path the
                // documents use.
                let table = paths.table();
                let targets: HashSet<PathId> = paths
                    .match_paths(&self.index.def.target)
                    .into_iter()
                    .collect();
                let index = self.index.clone();
                self.pipeline = Some(Pipeline::new(
                    self.threads,
                    IN_FLIGHT,
                    "urdr-index-ranges",
                    move |ev: &mut ThreadEvaluator, doc: BuildDoc| {
                        let ev = ev.get_or_insert_with(|| factory());
                        let doc = doc.decode()?;
                        let postings = table.postings_of(&doc)?;
                        let entries = entries_with(&index, &**ev, &targets, &postings, &doc)?;
                        Ok((doc.doc_id(), entries))
                    },
                ));
            }
        }
        let done = match &mut self.pipeline {
            Some(p) => p.push(doc).map_err(helper_failed)?,
            None => {
                let doc = doc.decode()?;
                let entries = self
                    .ranges
                    .entries_of(self.index, eval, paths, &doc)
                    .await?;
                Some(Ok((id, entries)))
            }
        };
        if let Some(done) = done {
            let (doc, entries) = done?;
            self.keep(txn, doc, entries).await?;
        }
        Ok(())
    }

    /// Hands a document's entries to the sorter and writes its summary.
    async fn keep(&mut self, txn: &Txn<F>, doc: u64, entries: Vec<Entry>) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        for (k, flags, _, label) in &entries {
            self.sorter.push(k, &entry_value(*flags, label)?).await?;
        }
        // In document ID order, so these go in order too.
        self.ranges
            .by_doc
            .put(
                txn,
                &RangeIndex::<F>::by_doc_key(self.index.id, doc),
                &summary(&entries),
            )
            .await?;
        Ok(())
    }

    /// Writes every entry in key order in `txn`, with the summaries of the
    /// last documents.
    pub async fn finish(self, txn: &Txn<F>) -> Result<()> {
        let mut w = self.into_writer(txn).await?;
        while !w.write(txn, usize::MAX).await? {}
        w.close().await
    }

    /// Writes the summaries of the last documents in `txn`, sorts the
    /// entries and returns a writer for them, so a caller that need not
    /// add them in one transaction can write them in batches
    /// ([`RangeWriter::write`]).
    pub async fn into_writer(mut self, txn: &Txn<F>) -> Result<RangeWriter<'a, F>> {
        if let Some(mut p) = self.pipeline.take() {
            while p.pending() > 0 {
                let (doc, entries) = p.take_next().map_err(helper_failed)??;
                self.keep(txn, doc, entries).await?;
            }
        }
        Ok(RangeWriter {
            ranges: self.ranges,
            index: self.index,
            merged: self.sorter.finish().await?,
        })
    }
}

fn helper_failed(e: PipelineFailed) -> IndexError {
    corrupt(e.to_string())
}

/// The sorted entries of a [`RangeBuild`], written in key order by
/// [`write`](Self::write). [`close`](Self::close) removes the run files.
pub struct RangeWriter<'a, F: Fs + Clone> {
    ranges: &'a RangeIndex<F>,
    index: &'a RangeIndexHandle,
    merged: Merged<F>,
}

impl<F: Fs + Clone> fmt::Debug for RangeWriter<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeWriter")
            .field("index", &self.index.id)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> RangeWriter<'_, F> {
    /// Writes up to `max` more entries in `txn`; returns whether all are
    /// written.
    pub async fn write(&mut self, txn: &Txn<F>, max: usize) -> Result<bool> {
        for _ in 0..max {
            match self.merged.next().await? {
                Some((k, v)) => self.ranges.entries.put(txn, &k, &v).await?,
                None => return Ok(true),
            }
        }
        Ok(false)
    }

    /// Removes the run files.
    pub async fn close(self) -> Result<()> {
        self.merged.close().await
    }
}

/// Entries copied per read when a rebuild keeps other indexes' entries.
const OLD_BATCH: usize = 4096;

/// A rebuild of some range indexes in place, started with
/// [`RangeIndex::rebuild`] (decision `bulk-import`). The entries of each
/// document go in with [`push`](Self::push), which also writes the
/// document's summary; [`finish`](Self::finish) replaces the indexes'
/// entries by them. Each index then holds the same entries as if each
/// document had been added with [`RangeIndex::add`]. Dropped unfinished,
/// it leaves the entries as they were.
pub struct RangeRebuild<'a, F: Fs + Clone> {
    ranges: &'a RangeIndex<F>,
    /// The indexes whose entries are replaced.
    indexes: BTreeSet<u64>,
    sorter: Sorter<F>,
}

impl<F: Fs + Clone> fmt::Debug for RangeRebuild<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeRebuild")
            .field("indexes", &self.indexes)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> RangeRebuild<'_, F> {
    /// Takes one document's entries in one of the indexes and writes its
    /// summary in `txn`. Push each document once per index.
    ///
    /// # Errors
    /// Entries of an index this rebuild does not replace; storage errors,
    /// including those of the run files.
    pub async fn push(&mut self, txn: &Txn<F>, entries: RangeEntries) -> Result<()> {
        let RangeEntries {
            index,
            doc,
            entries,
        } = entries;
        if !self.indexes.contains(&index) {
            return Err(corrupt(format!(
                "entries of range index {index}, which is not being rebuilt"
            )));
        }
        if entries.is_empty() {
            return Ok(());
        }
        for (k, flags, _, label) in &entries {
            self.sorter.push(k, &entry_value(*flags, label)?).await?;
        }
        self.ranges
            .by_doc
            .put(
                txn,
                &RangeIndex::<F>::by_doc_key(index, doc),
                &summary(&entries),
            )
            .await?;
        Ok(())
    }

    /// Replaces the indexes' entries by those pushed, page by page and
    /// without logging each entry, as the value index rebuild does: the
    /// other range indexes' entries are copied as they are, these
    /// indexes' old ones are dropped, and the new tree is swapped in
    /// under the old root. Returns once the new entries are durable, and
    /// removes the run files.
    ///
    /// No transaction can run meanwhile, so finish the one the summaries
    /// were written in first.
    ///
    /// # Errors
    /// [`TxnError::Busy`](urdr_txn::TxnError::Busy) while a transaction
    /// runs, another rebuild is under way, or a snapshot older than the
    /// newest commit is in use; storage errors. The indexes keep their
    /// old entries unless the swap itself was logged.
    pub async fn finish(self) -> Result<()> {
        let Self {
            ranges,
            indexes,
            sorter,
        } = self;
        let mut merged = sorter.finish().await?;
        let written = Self::swap(ranges, &indexes, &mut merged).await;
        let closed = merged.close().await;
        written?;
        closed
    }

    async fn swap(
        ranges: &RangeIndex<F>,
        indexes: &BTreeSet<u64>,
        merged: &mut Merged<F>,
    ) -> Result<()> {
        let db = &ranges.db;
        let mut rebuild = ranges.entries.rebuild(db).await?;
        let s = rebuild.snapshot().clone();
        let mut next = merged.next().await?;
        // Where the entries kept next start; `None` once none can follow.
        let mut from = Some(Vec::new());
        for index in indexes {
            let prefix = index.to_be_bytes();
            // The other indexes' entries up to this index, ...
            if let Some(from) = &from {
                Self::copy(ranges, &mut rebuild, &s, from, Some(&prefix)).await?;
            }
            // ... then this index's new ones.
            while let Some((k, v)) = next.take_if(|(k, _)| k.starts_with(&prefix)) {
                rebuild.push(&k, &v).await?;
                next = merged.next().await?;
            }
            from = prefix_end(&prefix);
        }
        if next.is_some() {
            return Err(corrupt("range index entries out of order in a rebuild"));
        }
        // The entries after the last of them.
        if let Some(from) = &from {
            Self::copy(ranges, &mut rebuild, &s, from, None).await?;
        }
        rebuild.finish().await?;
        Ok(())
    }

    /// Copies the entries from `from` up to `to` as they are.
    async fn copy(
        ranges: &RangeIndex<F>,
        rebuild: &mut urdr_txn::Rebuild<F>,
        s: &Snapshot,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<()> {
        let mut from = from.to_vec();
        loop {
            let batch = ranges
                .entries
                .range_limit(&ranges.db, s, &from, to, OLD_BATCH)
                .await?;
            for (k, v) in &batch {
                rebuild.push(k, v).await?;
            }
            match batch.last() {
                Some((k, _)) if batch.len() == OLD_BATCH => {
                    from.clone_from(k);
                    from.push(0);
                }
                _ => return Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use proptest::prelude::*;

    fn key(ty: &KeyType, v: &str) -> Option<Vec<u8>> {
        let c = FieldCodec::new(ty).unwrap();
        let mut out = Vec::new();
        c.put(&mut out, &AtomicValue::untyped(v)).map(|_| out)
    }

    #[test]
    fn numbers_order_across_signs_and_scales() {
        let vals = [
            "-INF", "-1e10", "-1000", "-5.5", "-5", "-0.123", "-0.12", "0", "0.12", "0.123", "5",
            "5.5", "1000", "1e10", "INF",
        ];
        let keys: Vec<_> = vals
            .iter()
            .map(|v| key(&KeyType::Double, v).unwrap())
            .collect();
        for w in keys.windows(2) {
            assert!(w[0] < w[1], "{w:?}");
        }
        assert!(key(&KeyType::Double, "NaN").is_none());
        // Integers, decimals and doubles share one encoding.
        assert_eq!(
            key(&KeyType::Integer, "120"),
            key(&KeyType::Decimal, "120.0")
        );
        assert_eq!(
            key(&KeyType::Decimal, "1.5"),
            key(&KeyType::Double, "1.5e0")
        );
        assert_eq!(key(&KeyType::Integer, "-0"), key(&KeyType::Integer, "0"));
        assert!(key(&KeyType::Integer, "1.5").is_none());
    }

    #[test]
    fn dates_order_by_instant() {
        let a = key(&KeyType::Date, "1850-01-01").unwrap();
        let b = key(&KeyType::Date, "1850-01-02").unwrap();
        let c = key(&KeyType::Date, "-0005-01-01").unwrap();
        assert!(c < a && a < b);
        assert_eq!(
            key(&KeyType::DateTime, "2000-01-01T12:00:00+01:00"),
            key(&KeyType::DateTime, "2000-01-01T11:00:00Z")
        );
        assert!(key(&KeyType::Date, "1850").is_none());
    }

    #[test]
    fn definitions_round_trip() {
        let def = RangeIndexDef {
            target: vec![Step {
                axis: StepAxis::Descendant,
                kind: NodeTest::Element,
                name: NameTest::local("entry"),
            }],
            fields: vec![
                KeyField {
                    expr: "form/orth".into(),
                    ty: KeyType::String {
                        collation: Some("http://www.w3.org/2013/collation/UCA?lang=cs".into()),
                    },
                },
                KeyField {
                    expr: "@n".into(),
                    ty: KeyType::Integer,
                },
            ],
        };
        assert_eq!(RangeIndexDef::decode(&def.encode()).unwrap(), def);
        assert!(RangeIndexDef::decode(&def.encode()[..10]).is_err());
    }

    #[test]
    fn simple_evaluator_accepts_only_plain_paths() {
        let e = SimpleKeyEvaluator;
        for ok in [".", "@n", "form/orth", "./form", "*/@n", "sense/@xml-id"] {
            assert!(e.check(ok).is_ok(), "{ok}");
        }
        for bad in ["substring(., 1)", "@n/x", "a:b", "", "a//b", "a[1]"] {
            assert!(e.check(bad).is_err(), "{bad}");
        }
    }

    proptest! {
        #[test]
        fn number_keys_order_like_numbers(a in -1e12f64..1e12, b in -1e12f64..1e12) {
            let ka = key(&KeyType::Double, &format!("{a:e}")).unwrap();
            let kb = key(&KeyType::Double, &format!("{b:e}")).unwrap();
            prop_assert_eq!(ka.cmp(&kb), a.partial_cmp(&b).unwrap());
        }

        #[test]
        fn decimal_keys_order_like_decimals(a in -1_000_000i64..1_000_000, sa in 0u32..6,
                                            b in -1_000_000i64..1_000_000, sb in 0u32..6) {
            let s = |m: i64, sc: u32| {
                let neg = m < 0;
                let d = format!("{:0>width$}", m.unsigned_abs(), width = sc as usize + 1);
                let (i, f) = d.split_at(d.len() - sc as usize);
                format!("{}{i}.{f}", if neg { "-" } else { "" })
            };
            let (x, y) = (s(a, sa), s(b, sb));
            let ka = key(&KeyType::Decimal, &x).unwrap();
            let kb = key(&KeyType::Decimal, &y).unwrap();
            // Compare exactly by scaling to a common scale.
            let xa = i128::from(a) * 10i128.pow(6 - sa);
            let yb = i128::from(b) * 10i128.pow(6 - sb);
            prop_assert_eq!(ka.cmp(&kb), xa.cmp(&yb), "{} {}", x, y);
        }
    }
}
