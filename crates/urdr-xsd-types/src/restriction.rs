//! Constraining facets of user-defined simple types (XML Schema 1.1
//! Part 2, section 4.3), and the equality and order of values they use.
//!
//! A schema reader collects the facets of a simple type in a [`Facets`];
//! a validator normalizes a string with the type's whitespace facet,
//! parses it with the type's nearest built-in type, and then asks
//! [`Facets::check`] whether the facets accept it.

use std::borrow::Cow;
use std::cmp::Ordering;

use urdr_xdm::{AtomicType, AtomicValue, Payload};
use urdr_xsd_regex::Regex;

use crate::compare::{Comparison, compare};

/// The `whiteSpace` facet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WhiteSpace {
    /// Keep the string as it is.
    Preserve,
    /// Turn tabs and line ends into spaces.
    Replace,
    /// Replace, then trim and merge runs of spaces.
    Collapse,
}

impl WhiteSpace {
    /// The facet of a built-in type.
    pub fn of(ty: AtomicType) -> WhiteSpace {
        match ty {
            AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyAtomicType => {
                WhiteSpace::Preserve
            }
            AtomicType::NormalizedString => WhiteSpace::Replace,
            _ => WhiteSpace::Collapse,
        }
    }

    /// Applies the facet to `s`.
    pub fn apply(self, s: &str) -> Cow<'_, str> {
        match self {
            WhiteSpace::Preserve => s.into(),
            WhiteSpace::Replace => crate::whitespace(AtomicType::NormalizedString, s),
            WhiteSpace::Collapse => crate::collapse(s),
        }
    }
}

/// The `explicitTimezone` facet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExplicitTimezone {
    /// Values must have a timezone.
    Required,
    /// Values must not have a timezone.
    Prohibited,
    /// Either.
    Optional,
}

/// The `pattern` facets of one derivation step: a value must match one of
/// them.
#[derive(Debug, Clone)]
pub struct Patterns {
    /// The patterns as written, for messages.
    pub sources: Vec<String>,
    /// The compiled patterns, in the order of `sources`.
    pub compiled: Vec<Regex>,
}

/// The constraining facets in effect on a simple type: its own and those it
/// inherits from its base type.
///
/// For a list type the length facets count items, and enumeration values
/// are lists; for an atomic type an enumeration value is one value.
#[derive(Debug, Clone, Default)]
pub struct Facets {
    /// `length`.
    pub length: Option<u64>,
    /// `minLength`.
    pub min_length: Option<u64>,
    /// `maxLength`.
    pub max_length: Option<u64>,
    /// `pattern`, one entry per derivation step that has patterns; a value
    /// must match every step.
    pub patterns: Vec<Patterns>,
    /// `enumeration`: the values allowed, each a sequence of atomic values.
    pub enumeration: Option<Vec<Vec<AtomicValue>>>,
    /// `whiteSpace`, if the type restricts it.
    pub white_space: Option<WhiteSpace>,
    /// `maxInclusive`.
    pub max_inclusive: Option<AtomicValue>,
    /// `maxExclusive`.
    pub max_exclusive: Option<AtomicValue>,
    /// `minInclusive`.
    pub min_inclusive: Option<AtomicValue>,
    /// `minExclusive`.
    pub min_exclusive: Option<AtomicValue>,
    /// `totalDigits`.
    pub total_digits: Option<u32>,
    /// `fractionDigits`.
    pub fraction_digits: Option<u32>,
    /// `explicitTimezone`.
    pub explicit_timezone: Option<ExplicitTimezone>,
}

impl Facets {
    /// Whether the facets accept a value: `lexical` is the string after the
    /// whitespace facet, `values` the value it denotes (one atomic value, or
    /// the items of a list when `list` is true).
    ///
    /// # Errors
    /// The name of the validation rule broken, such as
    /// `cvc-pattern-valid`.
    pub fn check(
        &self,
        lexical: &str,
        values: &[AtomicValue],
        list: bool,
    ) -> Result<(), &'static str> {
        for step in &self.patterns {
            if !step
                .compiled
                .iter()
                .any(|r| r.is_match(lexical).unwrap_or(false))
            {
                return Err("cvc-pattern-valid");
            }
        }
        if let Some(allowed) = &self.enumeration
            && !allowed
                .iter()
                .any(|e| e.len() == values.len() && e.iter().zip(values).all(|(a, b)| equal(a, b)))
        {
            return Err("cvc-enumeration-valid");
        }
        let len = if list {
            Some(values.len() as u64)
        } else {
            values.first().and_then(length)
        };
        if let Some(len) = len {
            if self.length.is_some_and(|l| len != l) {
                return Err("cvc-length-valid");
            }
            if self.min_length.is_some_and(|l| len < l) {
                return Err("cvc-minLength-valid");
            }
            if self.max_length.is_some_and(|l| len > l) {
                return Err("cvc-maxLength-valid");
            }
        }
        if list {
            return Ok(());
        }
        let Some(v) = values.first() else {
            return Ok(());
        };
        let bound = |b: &Option<AtomicValue>, ok: fn(Ordering) -> bool| {
            b.as_ref().is_none_or(|b| order(v, b).is_some_and(ok))
        };
        if !bound(&self.min_inclusive, |o| o != Ordering::Less) {
            return Err("cvc-minInclusive-valid");
        }
        if !bound(&self.min_exclusive, |o| o == Ordering::Greater) {
            return Err("cvc-minExclusive-valid");
        }
        if !bound(&self.max_inclusive, |o| o != Ordering::Greater) {
            return Err("cvc-maxInclusive-valid");
        }
        if !bound(&self.max_exclusive, |o| o == Ordering::Less) {
            return Err("cvc-maxExclusive-valid");
        }
        if let Some((total, fraction)) = digits(v) {
            if self.total_digits.is_some_and(|t| total > t) {
                return Err("cvc-totalDigits-valid");
            }
            if self.fraction_digits.is_some_and(|f| fraction > f) {
                return Err("cvc-fractionDigits-valid");
            }
        }
        if let (Some(tz), Payload::DateTime(d)) = (self.explicit_timezone, v.payload()) {
            let ok = match tz {
                ExplicitTimezone::Required => d.timezone.is_some(),
                ExplicitTimezone::Prohibited => d.timezone.is_none(),
                ExplicitTimezone::Optional => true,
            };
            if !ok {
                return Err("cvc-explicitTimezone-valid");
            }
        }
        Ok(())
    }
}

/// The length of a value in the units of the length facets: characters
/// for strings and `xs:anyURI`, octets for binary types. `None` for types
/// whose length facets are always satisfied (`xs:QName`, `xs:NOTATION`)
/// or do not apply.
pub fn length(v: &AtomicValue) -> Option<u64> {
    match v.payload() {
        Payload::String(s) => Some(s.chars().count() as u64),
        Payload::Binary(b) => Some(b.len() as u64),
        _ => None,
    }
}

/// The number of significant digits of a decimal value, and of those after
/// the decimal point, for `totalDigits` and `fractionDigits`. `None` for
/// values that are not decimals.
pub fn digits(v: &AtomicValue) -> Option<(u32, u32)> {
    let (mantissa, scale) = match v.payload() {
        Payload::Integer(i) => (i.clone(), 0),
        Payload::Decimal(d) => (d.mantissa().clone(), d.scale()),
        _ => return None,
    };
    let text = mantissa.to_string();
    let digits = text.trim_start_matches('-').len() as u32;
    // Trailing zeros of an integer are significant only up to the point:
    // `100` has three digits; leading zeros of a fraction count up to it:
    // `0.05` has the digits `05` after the point.
    let total = if mantissa.is_zero() {
        1
    } else {
        digits.max(scale)
    };
    Some((total, scale))
}

/// Whether two values are equal or identical in XML Schema's sense, as an
/// enumeration compares them: values of different primitive types never
/// are, `NaN` is identical to itself, and a date or time with a timezone is
/// never equal to one without.
pub fn equal(a: &AtomicValue, b: &AtomicValue) -> bool {
    let (pa, pb) = (
        a.type_annotation().primitive(),
        b.type_annotation().primitive(),
    );
    if pa != pb {
        return false;
    }
    match (a.payload(), b.payload()) {
        (Payload::Float(x), Payload::Float(y)) => (x.is_nan() && y.is_nan()) || x == y,
        (Payload::Double(x), Payload::Double(y)) => (x.is_nan() && y.is_nan()) || x == y,
        (Payload::Duration(x), Payload::Duration(y)) => x == y,
        (Payload::DateTime(x), Payload::DateTime(y)) => {
            x.timezone.is_some() == y.timezone.is_some() && x.instant(0) == y.instant(0)
        }
        _ => compare(a, b, Comparison::Eq, 0).unwrap_or(false),
    }
}

/// The order of XML Schema between two values of the same primitive type,
/// for the bound facets. `None` when they are incomparable or their order
/// is indeterminate (a date with a timezone and one without that are less
/// than 14 hours apart, or durations such as `P1M` and `P30D`).
pub fn order(a: &AtomicValue, b: &AtomicValue) -> Option<Ordering> {
    if a.type_annotation().primitive() != b.type_annotation().primitive() {
        return None;
    }
    match (a.payload(), b.payload()) {
        (Payload::DateTime(x), Payload::DateTime(y)) => {
            match (x.timezone.is_some(), y.timezone.is_some()) {
                (true, true) | (false, false) => Some(x.instant(0).cmp(&y.instant(0))),
                // Without a timezone a value lies anywhere from -14:00 to
                // +14:00; the order is known only if both ends agree.
                (true, false) => {
                    let lo = x.instant(0).cmp(&y.instant(-840));
                    let hi = x.instant(0).cmp(&y.instant(840));
                    (lo == hi).then_some(lo)
                }
                (false, true) => {
                    let lo = x.instant(-840).cmp(&y.instant(0));
                    let hi = x.instant(840).cmp(&y.instant(0));
                    (lo == hi).then_some(lo)
                }
            }
        }
        (Payload::Duration(x), Payload::Duration(y)) => {
            // XML Schema 1.1 Part 2, section 3.3.6.2: durations are ordered
            // when adding them to each of four reference dates gives the
            // same order.
            const STARTS: [(i64, i64); 4] = [(1696, 9), (1697, 2), (1903, 3), (1903, 7)];
            let mut found = None;
            for (year, month) in STARTS {
                let o = after(year, month, x).cmp(&after(year, month, y));
                if found.is_some_and(|f| f != o) {
                    return None;
                }
                found = Some(o);
            }
            found
        }
        (Payload::Float(x), Payload::Float(y)) => x.partial_cmp(y),
        (Payload::Double(x), Payload::Double(y)) => x.partial_cmp(y),
        (Payload::Integer(_) | Payload::Decimal(_), Payload::Integer(_) | Payload::Decimal(_)) => {
            if compare(a, b, Comparison::Eq, 0).ok()? {
                Some(Ordering::Equal)
            } else if compare(a, b, Comparison::Lt, 0).ok()? {
                Some(Ordering::Less)
            } else {
                Some(Ordering::Greater)
            }
        }
        _ => None,
    }
}

/// The instant, in nanoseconds, of the first day of `month` in `year`
/// plus a duration.
fn after(year: i64, month: i64, d: &urdr_xdm::Duration) -> i128 {
    let months = year * 12 + (month - 1) + d.months();
    let (y, m) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    // Days from 1970-01-01 to the first of the month (Howard Hinnant's
    // days_from_civil).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    (i128::from(days) * 86_400 + i128::from(d.seconds())) * 1_000_000_000 + i128::from(d.nanos())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoPrefixes, parse};

    fn v(ty: AtomicType, s: &str) -> AtomicValue {
        match parse(ty, s, &NoPrefixes) {
            Ok(v) => v,
            Err(e) => panic!("{s}: {e}"),
        }
    }

    #[test]
    fn digits_count_significant_places() {
        let d = |s| digits(&v(AtomicType::Decimal, s));
        assert_eq!(d("123.45"), Some((5, 2)));
        assert_eq!(d("0.05"), Some((2, 2)));
        assert_eq!(d("100"), Some((3, 0)));
        assert_eq!(d("1.50"), Some((2, 1)));
        assert_eq!(d("0"), Some((1, 0)));
        assert_eq!(digits(&v(AtomicType::Integer, "-0042")), Some((2, 0)));
    }

    #[test]
    fn dates_with_and_without_timezones_are_partly_ordered() {
        let a = v(AtomicType::Date, "2000-01-01Z");
        assert_eq!(
            order(&a, &v(AtomicType::Date, "2000-01-01")),
            None,
            "within 14 hours"
        );
        assert_eq!(
            order(&a, &v(AtomicType::Date, "2000-01-03")),
            Some(Ordering::Less)
        );
        assert!(!equal(&a, &v(AtomicType::Date, "2000-01-01")));
        assert!(equal(&a, &v(AtomicType::Date, "2000-01-01+00:00")));
    }

    #[test]
    fn durations_are_partly_ordered() {
        let d = |s| v(AtomicType::Duration, s);
        assert_eq!(order(&d("P1M"), &d("P30D")), None);
        assert_eq!(order(&d("P1M"), &d("P27D")), Some(Ordering::Greater));
        assert_eq!(order(&d("P1D"), &d("PT23H")), Some(Ordering::Greater));
        assert_eq!(
            order(&d("P1997Y11M11DT15H"), &d("P1970Y01M01D")),
            Some(Ordering::Greater)
        );
        assert_eq!(order(&d("P1Y"), &d("P365D")), None);
        assert_eq!(order(&d("P1Y"), &d("P364D")), Some(Ordering::Greater));
    }

    #[test]
    fn facets_name_the_rule_broken() {
        let facets = Facets {
            max_length: Some(3),
            patterns: vec![Patterns {
                sources: vec!["[a-z]+".into()],
                compiled: vec![Regex::xsd("[a-z]+").unwrap_or_else(|e| panic!("{e}"))],
            }],
            ..Facets::default()
        };
        let s = |t: &str| facets.check(t, &[AtomicValue::string(t)], false);
        assert_eq!(s("abc"), Ok(()));
        assert_eq!(s("abcd"), Err("cvc-maxLength-valid"));
        assert_eq!(s("ab1"), Err("cvc-pattern-valid"));
        let numbers = Facets {
            min_exclusive: Some(v(AtomicType::Decimal, "0")),
            total_digits: Some(3),
            ..Facets::default()
        };
        let n = |t: &str| numbers.check(t, &[v(AtomicType::Decimal, t)], false);
        assert_eq!(n("1.25"), Ok(()));
        assert_eq!(n("0"), Err("cvc-minExclusive-valid"));
        assert_eq!(n("1.255"), Err("cvc-totalDigits-valid"));
    }
}
