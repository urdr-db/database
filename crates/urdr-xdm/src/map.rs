//! XDM maps and the `op:same-key` key equality they use.

use std::cell::OnceCell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use indexmap::IndexMap;
use indexmap::map::MutableKeys;
use rpds::HashTrieMap;

use crate::atomic::{AtomicType, AtomicValue, Payload};
use crate::datetime::Duration;
use crate::numeric::Decimal;
use crate::qname::QName;
use crate::sent::{SentMap, SentSequence};
use crate::sequence::Sequence;

/// An atomic value used as a map key, compared with XPath's `op:same-key`.
///
/// Under `op:same-key`:
/// - strings, `xs:anyURI` and `xs:untypedAtomic` values match by codepoints;
/// - numbers of any numeric type match by exact mathematical value (so the
///   integer `1`, the decimal `1.0` and the double `1e0` are one key, while the
///   decimal `0.1` and the double `0.1e0` are not); NaN matches NaN and `-0`
///   matches `+0`;
/// - date/time values match when they have the same primitive type, both have or
///   both lack a timezone, and they denote the same point in time;
/// - durations match when their months and seconds are equal;
/// - other values match when they have the same primitive type and equal values.
///
/// [`Hash`] is consistent with this equality.
#[derive(Clone)]
pub struct MapKey(AtomicValue);

#[derive(PartialEq, Eq, Hash)]
enum NumKey {
    NaN,
    PosInf,
    NegInf,
    Finite(Decimal),
}

#[derive(PartialEq, Eq, Hash)]
enum KeyRepr<'a> {
    Str(&'a str),
    Bool(bool),
    Num(NumKey),
    Dur(Duration),
    Time {
        primitive: AtomicType,
        has_tz: bool,
        instant: (i64, u32),
    },
    Binary {
        primitive: AtomicType,
        bytes: &'a [u8],
    },
    Name {
        primitive: AtomicType,
        name: &'a QName,
    },
}

fn float_key(v: f64) -> NumKey {
    if v.is_nan() {
        NumKey::NaN
    } else if v == f64::INFINITY {
        NumKey::PosInf
    } else if v == f64::NEG_INFINITY {
        NumKey::NegInf
    } else if v.fract() == 0.0 && v.abs() < 9.0e18 {
        // Integral and inside the i64 range: no big-integer arithmetic needed.
        NumKey::Finite(Decimal::from(v as i64))
    } else {
        match Decimal::from_f64_exact(v) {
            Some(d) => NumKey::Finite(d),
            None => NumKey::NaN, // unreachable: v is finite here
        }
    }
}

impl MapKey {
    /// Wraps an atomic value as a key.
    pub fn new(value: AtomicValue) -> Self {
        Self(value)
    }

    /// The key's original value.
    pub fn value(&self) -> &AtomicValue {
        &self.0
    }

    /// Consumes the key and returns its value.
    pub fn into_value(self) -> AtomicValue {
        self.0
    }

    fn repr(&self) -> KeyRepr<'_> {
        let primitive = self.0.type_annotation().primitive();
        match self.0.payload() {
            Payload::String(s) => KeyRepr::Str(s),
            Payload::Boolean(b) => KeyRepr::Bool(*b),
            Payload::Integer(i) => KeyRepr::Num(NumKey::Finite(Decimal::from(i.clone()))),
            Payload::Decimal(d) => KeyRepr::Num(NumKey::Finite(d.clone())),
            Payload::Float(f) => KeyRepr::Num(float_key(f64::from(*f))),
            Payload::Double(d) => KeyRepr::Num(float_key(*d)),
            Payload::Duration(d) => KeyRepr::Dur(*d),
            Payload::DateTime(dt) => KeyRepr::Time {
                primitive,
                has_tz: dt.timezone.is_some(),
                instant: dt.instant(0),
            },
            Payload::Binary(bytes) => KeyRepr::Binary { primitive, bytes },
            Payload::QName(name) => KeyRepr::Name { primitive, name },
        }
    }
}

impl From<AtomicValue> for MapKey {
    fn from(value: AtomicValue) -> Self {
        Self(value)
    }
}

impl PartialEq for MapKey {
    fn eq(&self, other: &Self) -> bool {
        self.repr() == other.repr()
    }
}

impl Eq for MapKey {}

impl Hash for MapKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.repr().hash(state);
    }
}

impl fmt::Debug for MapKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// An XDM map: an immutable set of entries from atomic keys to sequences.
///
/// Entries keep insertion order (XQuery 4.0 requires it; 3.1 leaves the order
/// unspecified). Cloning is a reference-count increment.
///
/// A small map is a hash table, copied whole when a shared map changes. A
/// map that grows past 32 entries becomes persistent, a hash array
/// mapped trie: a changed copy shares most of its structure with the
/// original, so `map:put` and `map:remove` on a large map copy only the few
/// trie nodes on the key's path, even when the original is still in use.
/// There each entry records its place in insertion order, and iterating
/// sorts by it.
///
/// A large map that another thread made is read where it is kept
/// ([`SentMap`]): the thread that reads it makes a value of its own of
/// an entry when it first reads that entry, and of no other, so a
/// thread that looks a few keys up in a table of a whole document does
/// not copy the table. Such a map becomes a persistent one of the
/// thread the first time it is changed.
///
/// Equality compares entries regardless of order, with keys matched by
/// `op:same-key` and values by sequence equality.
///
/// The map is one pointer wide, so an item that holds one stays small.
#[derive(Clone, Default)]
pub struct XdmMap(Rc<Repr>);

/// The most entries a map holds as a plain hash table.
pub(crate) const SMALL: usize = 32;

#[derive(Clone)]
enum Repr {
    Small(IndexMap<MapKey, Sequence>),
    Large {
        /// Each key's entry: its place in insertion order and its value.
        entries: HashTrieMap<MapKey, (u64, Sequence)>,
        /// The place the next new key takes.
        next: u64,
    },
    /// A map another thread made, read where it is kept.
    Far {
        sent: SentMap,
        /// This thread's value of each entry, in the order of `sent`:
        /// made when the entry is first read.
        read: Box<[OnceCell<Sequence>]>,
    },
}

/// This thread's value of the entry `sent` of a far map, kept in `cell`.
fn far_value<'a>(cell: &'a OnceCell<Sequence>, sent: &SentSequence) -> &'a Sequence {
    cell.get_or_init(|| sent.to_local())
}

impl Default for Repr {
    fn default() -> Self {
        Repr::Small(IndexMap::new())
    }
}

impl XdmMap {
    /// Where the entries are kept, if another map holds the same storage.
    pub(crate) fn shared_storage(&self) -> Option<usize> {
        (Rc::strong_count(&self.0) > 1).then(|| Rc::as_ptr(&self.0).addr())
    }

    /// The empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// The map `sent` holds, read where it is kept: an entry is made a
    /// value of this thread when it is first read.
    pub(crate) fn far(sent: SentMap) -> Self {
        let read = (0..sent.len()).map(|_| OnceCell::new()).collect();
        XdmMap(Rc::new(Repr::Far { sent, read }))
    }

    /// The form the map was read from, if it is still read where that
    /// is kept.
    pub(crate) fn as_far(&self) -> Option<&SentMap> {
        match &*self.0 {
            Repr::Far { sent, .. } => Some(sent),
            _ => None,
        }
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        match &*self.0 {
            Repr::Small(m) => m.len(),
            Repr::Large { entries, .. } => entries.size(),
            Repr::Far { sent, .. } => sent.len(),
        }
    }

    /// Returns `true` if the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value for a key, if present.
    pub fn get(&self, key: &AtomicValue) -> Option<&Sequence> {
        let key = MapKey(key.clone());
        match &*self.0 {
            Repr::Small(m) => m.get(&key),
            Repr::Large { entries, .. } => entries.get(&key).map(|(_, v)| v),
            Repr::Far { sent, read } => {
                let at = sent.place(&key)?;
                let (_, value) = sent.entries().get(at)?;
                Some(far_value(read.get(at)?, value))
            }
        }
    }

    /// Returns `true` if the map has an entry for the key.
    pub fn contains_key(&self, key: &AtomicValue) -> bool {
        self.get(key).is_some()
    }

    /// Adds an entry, replacing any entry with the same key (both the key value
    /// and the sequence) in its current position.
    pub fn insert(&mut self, key: AtomicValue, value: Sequence) {
        let key = MapKey(key);
        // A shared small map is copied whole; a shared large one copies
        // one pointer, and then only the trie nodes on the key's path.
        let repr = Rc::make_mut(&mut self.0);
        repr.at_hand();
        if let Repr::Small(m) = repr {
            if let Some(i) = m.get_index_of(&key) {
                if let Some((k, v)) = m.get_index_mut2(i) {
                    *k = key;
                    *v = value;
                }
                return;
            }
            if m.len() < SMALL {
                m.insert(key, value);
                return;
            }
            *repr = Repr::large(std::mem::take(m));
        }
        if let Repr::Large { entries, next } = repr {
            let place = match entries.get(&key) {
                Some((place, _)) => {
                    let place = *place;
                    // Replacing the entry replaces the key value too.
                    entries.remove_mut(&key);
                    place
                }
                None => {
                    *next += 1;
                    *next - 1
                }
            };
            entries.insert_mut(key, (place, value));
        }
    }

    /// Removes the entry for a key, returning its value.
    pub fn remove(&mut self, key: &AtomicValue) -> Option<Sequence> {
        let probe = MapKey(key.clone());
        if !self.contains_key(key) {
            return None;
        }
        let repr = Rc::make_mut(&mut self.0);
        repr.at_hand();
        match repr {
            Repr::Small(m) => m.shift_remove(&probe),
            Repr::Large { entries, .. } => {
                let value = entries.get(&probe).map(|(_, v)| v.clone());
                entries.remove_mut(&probe);
                value
            }
            // Made a map of this thread just above.
            Repr::Far { .. } => None,
        }
    }

    /// The entries in insertion order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&AtomicValue, &Sequence)> {
        match &*self.0 {
            Repr::Small(m) => Iter::Small(m.iter()),
            Repr::Large { entries, .. } => {
                let mut sorted: Vec<_> = entries
                    .iter()
                    .map(|(k, (place, v))| (*place, k, v))
                    .collect();
                sorted.sort_unstable_by_key(|(place, _, _)| *place);
                Iter::Large(sorted.into_iter())
            }
            Repr::Far { sent, read } => Iter::Far(sent.entries().iter().zip(read.iter())),
        }
    }

    /// The keys in insertion order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &AtomicValue> {
        self.iter().map(|(k, _)| k)
    }
}

impl Repr {
    /// A large map with the entries of `small`, in the same order.
    fn large(small: IndexMap<MapKey, Sequence>) -> Self {
        let mut entries = HashTrieMap::new_with_degree(TRIE_DEGREE);
        let mut next = 0;
        for (k, v) in small {
            entries.insert_mut(k, (next, v));
            next += 1;
        }
        Repr::Large { entries, next }
    }

    /// Makes a far map a map of this thread, with the same entries in
    /// the same order, before it is changed. Any other map is left as
    /// it is.
    fn at_hand(&mut self) {
        if !matches!(self, Repr::Far { .. }) {
            return;
        }
        let Repr::Far { sent, read } = std::mem::take(self) else {
            return;
        };
        let mut entries = HashTrieMap::new_with_degree(TRIE_DEGREE);
        let mut next = 0;
        for ((key, value), cell) in sent.entries().iter().zip(read.into_vec()) {
            let value = cell.into_inner().unwrap_or_else(|| value.to_local());
            entries.insert_mut(MapKey(key.clone()), (next, value));
            next += 1;
        }
        *self = Repr::Large { entries, next };
    }
}

/// The trie's branching factor. Copying a node touches each child's
/// reference count, so a narrower trie than the default (64) makes changes
/// to shared maps cheaper; lookups go a level or two deeper.
const TRIE_DEGREE: u8 = 16;

/// A map's entries in insertion order.
enum Iter<'a> {
    Small(indexmap::map::Iter<'a, MapKey, Sequence>),
    Large(std::vec::IntoIter<(u64, &'a MapKey, &'a Sequence)>),
    Far(
        std::iter::Zip<
            std::slice::Iter<'a, (AtomicValue, SentSequence)>,
            std::slice::Iter<'a, OnceCell<Sequence>>,
        >,
    ),
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a AtomicValue, &'a Sequence);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Iter::Small(i) => i.next().map(|(k, v)| (&k.0, v)),
            Iter::Large(i) => i.next().map(|(_, k, v)| (&k.0, v)),
            Iter::Far(i) => i
                .next()
                .map(|((key, value), cell)| (key, far_value(cell, value))),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Iter::Small(i) => i.size_hint(),
            Iter::Large(i) => i.size_hint(),
            Iter::Far(i) => i.size_hint(),
        }
    }
}

impl ExactSizeIterator for Iter<'_> {}

impl FromIterator<(AtomicValue, Sequence)> for XdmMap {
    /// Builds a map; a later entry replaces an earlier one with the same key.
    fn from_iter<I: IntoIterator<Item = (AtomicValue, Sequence)>>(iter: I) -> Self {
        let mut map = XdmMap::new();
        for (k, v) in iter {
            map.insert(k, v);
        }
        map
    }
}

impl PartialEq for XdmMap {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
            || self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl Eq for XdmMap {}

impl fmt::Debug for XdmMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::DateTime;
    use crate::numeric::Integer;

    fn key(v: AtomicValue) -> MapKey {
        MapKey::new(v)
    }

    #[test]
    fn numbers_match_by_exact_value() {
        let one = key(AtomicValue::integer(1));
        assert_eq!(
            one,
            key(AtomicValue::decimal(Decimal::new(Integer::from(10), 1)))
        );
        assert_eq!(one, key(AtomicValue::double(1.0)));
        assert_eq!(one, key(AtomicValue::float(1.0)));
        assert_ne!(
            key(AtomicValue::decimal(Decimal::new(Integer::from(1), 1))),
            key(AtomicValue::double(0.1))
        );
        assert_eq!(
            key(AtomicValue::double(f64::NAN)),
            key(AtomicValue::float(f32::NAN))
        );
        assert_eq!(
            key(AtomicValue::double(0.0)),
            key(AtomicValue::double(-0.0))
        );
        assert_eq!(key(AtomicValue::double(0.5)), key(AtomicValue::float(0.5)));
        assert_ne!(
            key(AtomicValue::double(f64::INFINITY)),
            key(AtomicValue::double(f64::NEG_INFINITY))
        );
    }

    #[test]
    fn strings_match_across_string_types() {
        assert_eq!(
            key(AtomicValue::string("a")),
            key(AtomicValue::untyped("a"))
        );
        assert_eq!(
            key(AtomicValue::string("a")),
            key(AtomicValue::any_uri("a"))
        );
        assert_ne!(key(AtomicValue::string("1")), key(AtomicValue::integer(1)));
    }

    #[test]
    fn date_times_match_by_instant_and_timezone_presence() {
        let dt = |hour, tz| {
            AtomicValue::new(
                AtomicType::DateTime,
                Payload::DateTime(DateTime {
                    hour,
                    timezone: tz,
                    ..DateTime::REFERENCE
                }),
            )
            .map(key)
        };
        assert_eq!(dt(12, Some(0)).ok(), dt(13, Some(60)).ok());
        assert_ne!(dt(12, Some(0)).ok(), dt(12, None).ok());
        assert_eq!(dt(12, None).ok(), dt(12, None).ok());
    }

    #[test]
    fn insert_replaces_in_place() {
        let mut m = XdmMap::new();
        m.insert(AtomicValue::integer(1), Sequence::empty());
        m.insert(AtomicValue::string("b"), Sequence::empty());
        m.insert(
            AtomicValue::double(1.0),
            Sequence::from(AtomicValue::boolean(true)),
        );
        assert_eq!(m.len(), 2);
        let keys: Vec<_> = m.keys().cloned().collect();
        assert_eq!(
            keys,
            vec![AtomicValue::double(1.0), AtomicValue::string("b")]
        );
        assert_eq!(
            m.remove(&AtomicValue::integer(1)),
            Some(Sequence::from(AtomicValue::boolean(true)))
        );
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn shared_maps_copy_on_write() {
        let mut a = XdmMap::new();
        a.insert(AtomicValue::integer(1), Sequence::empty());
        let mut b = a.clone();
        b.insert(AtomicValue::integer(2), Sequence::empty());
        assert_eq!(a.len(), 1);
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn large_maps_keep_order_and_share_structure() {
        let n = |i: i64| AtomicValue::integer(i);
        let mut a: XdmMap = (0..100).map(|i| (n(i), Sequence::empty())).collect();
        assert_eq!(a.len(), 100);
        assert!(matches!(&*a.0, Repr::Large { .. }));
        let mut b = a.clone();
        b.insert(n(500), Sequence::empty());
        assert_eq!(b.remove(&n(3)), Some(Sequence::empty()));
        // Replacing an entry keeps its place, with the new key value.
        b.insert(AtomicValue::double(7.0), Sequence::from(n(1)));
        assert_eq!((a.len(), b.len()), (100, 100));
        assert!(a.contains_key(&n(3)) && !b.contains_key(&n(3)));
        assert!(!a.contains_key(&n(500)));
        let keys: Vec<_> = b.keys().cloned().collect();
        assert_eq!(keys[..4], [n(0), n(1), n(2), n(4)]);
        assert_eq!(keys[6], AtomicValue::double(7.0));
        assert_eq!(keys.last(), Some(&n(500)));
        assert_eq!(b.iter().len(), 100);
        // Equality ignores order and representation.
        a.remove(&n(3));
        a.insert(n(500), Sequence::empty());
        a.insert(n(7), Sequence::from(n(1)));
        assert_eq!(a, b);
        let small: XdmMap = (0..3).map(|i| (n(i), Sequence::empty())).collect();
        let mut shrunk = small.clone();
        for i in 3..40 {
            shrunk.insert(n(i), Sequence::empty());
        }
        for i in 3..40 {
            shrunk.remove(&n(i));
        }
        assert_eq!(small, shrunk);
    }
}
