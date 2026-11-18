//! Arbitrary-precision `xs:integer` and `xs:decimal` values.
//!
//! Both types keep small values inline (an `i64`) and fall back to a shared
//! [`BigInt`] only when a value leaves the `i64` range, so the common case never
//! allocates. Values are always kept in a canonical form, which makes the derived
//! equality and hashing agree with numeric equality.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};

/// An `xs:integer` value of unbounded size.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Integer(IntRepr);

// Invariant: `Big` holds only values outside the `i64` range.
#[derive(Clone, PartialEq, Eq, Hash)]
enum IntRepr {
    Small(i64),
    Big(Arc<BigInt>),
}

impl Integer {
    /// The integer zero.
    pub const ZERO: Integer = Integer(IntRepr::Small(0));

    /// Creates an integer from a big integer, keeping it inline when it fits in an `i64`.
    pub fn from_bigint(value: BigInt) -> Self {
        match value.to_i64() {
            Some(v) => Integer(IntRepr::Small(v)),
            None => Integer(IntRepr::Big(Arc::new(value))),
        }
    }

    /// Returns the value as an `i64` if it fits.
    pub fn to_i64(&self) -> Option<i64> {
        match &self.0 {
            IntRepr::Small(v) => Some(*v),
            IntRepr::Big(_) => None,
        }
    }

    /// Returns the value as a big integer.
    pub fn to_bigint(&self) -> BigInt {
        match &self.0 {
            IntRepr::Small(v) => BigInt::from(*v),
            IntRepr::Big(b) => (**b).clone(),
        }
    }

    /// Returns -1, 0 or 1 according to the sign of the value.
    pub fn signum(&self) -> i32 {
        match &self.0 {
            IntRepr::Small(v) => v.signum() as i32,
            IntRepr::Big(b) => {
                if b.is_negative() {
                    -1
                } else {
                    1
                }
            }
        }
    }

    /// Returns `true` if the value is zero.
    pub fn is_zero(&self) -> bool {
        matches!(self.0, IntRepr::Small(0))
    }

    /// Returns the sum of two integers.
    pub fn add(&self, other: &Integer) -> Integer {
        if let (IntRepr::Small(a), IntRepr::Small(b)) = (&self.0, &other.0) {
            if let Some(v) = a.checked_add(*b) {
                return Integer(IntRepr::Small(v));
            }
        }
        Integer::from_bigint(self.to_bigint() + other.to_bigint())
    }

    /// Returns the difference of two integers.
    pub fn sub(&self, other: &Integer) -> Integer {
        if let (IntRepr::Small(a), IntRepr::Small(b)) = (&self.0, &other.0) {
            if let Some(v) = a.checked_sub(*b) {
                return Integer(IntRepr::Small(v));
            }
        }
        Integer::from_bigint(self.to_bigint() - other.to_bigint())
    }

    /// Returns the product of two integers.
    pub fn mul(&self, other: &Integer) -> Integer {
        if let (IntRepr::Small(a), IntRepr::Small(b)) = (&self.0, &other.0) {
            if let Some(v) = a.checked_mul(*b) {
                return Integer(IntRepr::Small(v));
            }
        }
        Integer::from_bigint(self.to_bigint() * other.to_bigint())
    }

    /// Returns the negated value.
    pub fn neg(&self) -> Integer {
        match &self.0 {
            IntRepr::Small(v) => match v.checked_neg() {
                Some(n) => Integer(IntRepr::Small(n)),
                None => Integer::from_bigint(-BigInt::from(*v)),
            },
            IntRepr::Big(b) => Integer::from_bigint(-(**b).clone()),
        }
    }
}

impl From<i64> for Integer {
    fn from(value: i64) -> Self {
        Integer(IntRepr::Small(value))
    }
}

impl From<i32> for Integer {
    fn from(value: i32) -> Self {
        Integer(IntRepr::Small(i64::from(value)))
    }
}

impl From<u64> for Integer {
    fn from(value: u64) -> Self {
        Integer::from_bigint(BigInt::from(value))
    }
}

impl From<BigInt> for Integer {
    fn from(value: BigInt) -> Self {
        Integer::from_bigint(value)
    }
}

impl Ord for Integer {
    fn cmp(&self, other: &Self) -> Ordering {
        match (&self.0, &other.0) {
            (IntRepr::Small(a), IntRepr::Small(b)) => a.cmp(b),
            _ => self.to_bigint().cmp(&other.to_bigint()),
        }
    }
}

impl PartialOrd for Integer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Formats the canonical lexical form: optional `-` and decimal digits without leading zeros.
impl fmt::Display for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            IntRepr::Small(v) => write!(f, "{v}"),
            IntRepr::Big(b) => write!(f, "{b}"),
        }
    }
}

impl fmt::Debug for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// An `xs:decimal` value of unbounded precision: `mantissa × 10^-scale`.
///
/// The value is kept normalized: the mantissa has no trailing decimal zeros
/// (unless the scale is zero), so `1.50` and `1.5` are the same value with the same
/// representation.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Decimal {
    mantissa: Integer,
    scale: u32,
}

fn pow10(n: u32) -> BigInt {
    num_traits::pow(BigInt::from(10u8), n as usize)
}

impl Decimal {
    /// The decimal zero.
    pub const ZERO: Decimal = Decimal {
        mantissa: Integer::ZERO,
        scale: 0,
    };

    /// Creates the decimal `mantissa × 10^-scale`, normalizing it.
    pub fn new(mantissa: Integer, scale: u32) -> Self {
        if scale == 0 || mantissa.is_zero() {
            return Decimal {
                mantissa: if scale == 0 { mantissa } else { Integer::ZERO },
                scale: 0,
            };
        }
        let mut scale = scale;
        match mantissa.0 {
            IntRepr::Small(mut m) => {
                while scale > 0 && m % 10 == 0 {
                    m /= 10;
                    scale -= 1;
                }
                Decimal {
                    mantissa: Integer(IntRepr::Small(m)),
                    scale,
                }
            }
            IntRepr::Big(b) => {
                let ten = BigInt::from(10u8);
                let mut m = (*b).clone();
                while scale > 0 && (&m % &ten).is_zero() {
                    m /= &ten;
                    scale -= 1;
                }
                Decimal {
                    mantissa: Integer::from_bigint(m),
                    scale,
                }
            }
        }
    }

    /// The mantissa of the normalized value.
    pub fn mantissa(&self) -> &Integer {
        &self.mantissa
    }

    /// The number of decimal digits after the point in the normalized value.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// Returns -1, 0 or 1 according to the sign of the value.
    pub fn signum(&self) -> i32 {
        self.mantissa.signum()
    }

    /// Returns `true` if the value has no fractional part.
    pub fn is_integer(&self) -> bool {
        self.scale == 0
    }

    /// Returns the integer value if the decimal has no fractional part.
    pub fn to_integer(&self) -> Option<Integer> {
        self.is_integer().then(|| self.mantissa.clone())
    }

    /// Returns the exact decimal value of a finite `f64`, or `None` for NaN and infinities.
    ///
    /// Every finite binary floating-point number has a finite decimal expansion,
    /// so this conversion loses nothing. It is used where XPath compares numbers by
    /// exact value, such as `op:same-key`.
    pub fn from_f64_exact(value: f64) -> Option<Decimal> {
        if !value.is_finite() {
            return None;
        }
        if value == 0.0 {
            return Some(Decimal::ZERO);
        }
        let bits = value.to_bits();
        let negative = bits >> 63 == 1;
        let exp_bits = ((bits >> 52) & 0x7ff) as i32;
        let frac = bits & ((1u64 << 52) - 1);
        let (mant, exp) = if exp_bits == 0 {
            (frac, -1074)
        } else {
            (frac | (1u64 << 52), exp_bits - 1075)
        };
        let mut m = BigInt::from(mant);
        if negative {
            m = -m;
        }
        if exp >= 0 {
            Some(Decimal::from(Integer::from_bigint(m << exp as usize)))
        } else {
            // m / 2^k = m × 5^k / 10^k
            let k = exp.unsigned_abs();
            let five_k = num_traits::pow(BigInt::from(5u8), k as usize);
            Some(Decimal::new(Integer::from_bigint(m * five_k), k))
        }
    }

    /// Returns the sum of two decimals.
    pub fn add(&self, other: &Decimal) -> Decimal {
        let (a, b, scale) = self.aligned(other);
        Decimal::new(a.add(&b), scale)
    }

    /// Returns the difference of two decimals.
    pub fn sub(&self, other: &Decimal) -> Decimal {
        let (a, b, scale) = self.aligned(other);
        Decimal::new(a.sub(&b), scale)
    }

    /// Returns the product of two decimals.
    pub fn mul(&self, other: &Decimal) -> Decimal {
        Decimal::new(self.mantissa.mul(&other.mantissa), self.scale + other.scale)
    }

    /// Returns the negated value.
    pub fn neg(&self) -> Decimal {
        Decimal {
            mantissa: self.mantissa.neg(),
            scale: self.scale,
        }
    }

    /// Both mantissas rescaled to the larger of the two scales.
    fn aligned(&self, other: &Decimal) -> (Integer, Integer, u32) {
        let scale = self.scale.max(other.scale);
        let up = |d: &Decimal| {
            if d.scale == scale {
                d.mantissa.clone()
            } else {
                Integer::from_bigint(d.mantissa.to_bigint() * pow10(scale - d.scale))
            }
        };
        (up(self), up(other), scale)
    }
}

impl From<Integer> for Decimal {
    fn from(value: Integer) -> Self {
        Decimal {
            mantissa: value,
            scale: 0,
        }
    }
}

impl From<i64> for Decimal {
    fn from(value: i64) -> Self {
        Decimal::from(Integer::from(value))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let (sa, sb) = (self.signum(), other.signum());
        if sa != sb {
            return sa.cmp(&sb);
        }
        if self.scale == other.scale {
            return self.mantissa.cmp(&other.mantissa);
        }
        let (a, b, _) = self.aligned(other);
        a.cmp(&b)
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Formats the XPath canonical form: no exponent, no trailing fractional zeros,
/// and no decimal point for integral values (`1`, `-0.5`, `12.25`).
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.scale == 0 {
            return fmt::Display::fmt(&self.mantissa, f);
        }
        let digits = self.mantissa.to_bigint().abs().to_string();
        let scale = self.scale as usize;
        if self.signum() < 0 {
            f.write_str("-")?;
        }
        if digits.len() > scale {
            let (int, frac) = digits.split_at(digits.len() - scale);
            write!(f, "{int}.{frac}")
        } else {
            write!(f, "0.{}{digits}", "0".repeat(scale - digits.len()))
        }
    }
}

impl fmt::Debug for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(m: i64, s: u32) -> Decimal {
        Decimal::new(Integer::from(m), s)
    }

    #[test]
    fn integer_overflows_into_big_and_back() {
        let max = Integer::from(i64::MAX);
        let big = max.add(&Integer::from(1));
        assert!(big.to_i64().is_none());
        assert_eq!(big.sub(&Integer::from(1)), max);
        assert_eq!(big.sub(&Integer::from(1)).to_i64(), Some(i64::MAX));
        assert_eq!(
            Integer::from(i64::MIN).neg().to_string(),
            "9223372036854775808"
        );
    }

    #[test]
    fn decimal_normalizes() {
        assert_eq!(dec(150, 2), dec(15, 1));
        assert_eq!(dec(0, 5), Decimal::ZERO);
        assert_eq!(dec(1000, 3).scale(), 0);
    }

    #[test]
    fn decimal_display() {
        assert_eq!(dec(15, 1).to_string(), "1.5");
        assert_eq!(dec(-5, 1).to_string(), "-0.5");
        assert_eq!(dec(5, 3).to_string(), "0.005");
        assert_eq!(dec(1225, 2).to_string(), "12.25");
        assert_eq!(dec(1000, 3).to_string(), "1");
    }

    #[test]
    fn decimal_order_across_scales() {
        assert!(dec(15, 1) < dec(2, 0));
        assert!(dec(-15, 1) < dec(-1, 0));
        assert!(dec(1, 3) > dec(-1, 0));
    }

    #[test]
    fn exact_f64() {
        assert_eq!(Decimal::from_f64_exact(0.5), Some(dec(5, 1)));
        assert_eq!(Decimal::from_f64_exact(-2.0), Some(dec(-2, 0)));
        assert_eq!(Decimal::from_f64_exact(-0.0), Some(Decimal::ZERO));
        assert_eq!(Decimal::from_f64_exact(f64::NAN), None);
        // 0.1 is not exactly representable.
        assert_ne!(Decimal::from_f64_exact(0.1), Some(dec(1, 1)));
        let tiny = Decimal::from_f64_exact(f64::from_bits(1)).expect("finite");
        assert_eq!(tiny.scale(), 1074);
    }

    #[test]
    fn decimal_arithmetic() {
        assert_eq!(dec(15, 1).add(&dec(25, 2)), dec(175, 2));
        assert_eq!(dec(15, 1).sub(&dec(15, 1)), Decimal::ZERO);
        assert_eq!(dec(15, 1).mul(&dec(2, 0)), dec(3, 0));
    }
}
