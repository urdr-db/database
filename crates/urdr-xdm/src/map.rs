//! XDM maps and the `op:same-key` key equality they use.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use indexmap::IndexMap;
use indexmap::map::MutableKeys;

use crate::atomic::{AtomicType, AtomicValue, Payload};
use crate::datetime::Duration;
use crate::numeric::Decimal;
use crate::qname::QName;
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
/// unspecified). Cloning is a reference-count increment; modifying a map that is
/// shared copies it first.
///
/// Equality compares entries regardless of order, with keys matched by
/// `op:same-key` and values by sequence equality.
#[derive(Clone, Default)]
pub struct XdmMap(Arc<IndexMap<MapKey, Sequence>>);

impl XdmMap {
    /// The empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value for a key, if present.
    pub fn get(&self, key: &AtomicValue) -> Option<&Sequence> {
        self.0.get(&MapKey(key.clone()))
    }

    /// Returns `true` if the map has an entry for the key.
    pub fn contains_key(&self, key: &AtomicValue) -> bool {
        self.0.contains_key(&MapKey(key.clone()))
    }

    /// Adds an entry, replacing any entry with the same key (both the key value
    /// and the sequence) in its current position.
    pub fn insert(&mut self, key: AtomicValue, value: Sequence) {
        let map = Arc::make_mut(&mut self.0);
        let key = MapKey(key);
        match map.get_index_of(&key) {
            Some(i) => {
                if let Some((k, v)) = map.get_index_mut2(i) {
                    *k = key;
                    *v = value;
                }
            }
            None => {
                map.insert(key, value);
            }
        }
    }

    /// Removes the entry for a key, returning its value.
    pub fn remove(&mut self, key: &AtomicValue) -> Option<Sequence> {
        let probe = MapKey(key.clone());
        if !self.0.contains_key(&probe) {
            return None;
        }
        Arc::make_mut(&mut self.0).shift_remove(&probe)
    }

    /// The entries in insertion order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&AtomicValue, &Sequence)> {
        self.0.iter().map(|(k, v)| (&k.0, v))
    }

    /// The keys in insertion order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &AtomicValue> {
        self.0.keys().map(|k| &k.0)
    }
}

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
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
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
}
