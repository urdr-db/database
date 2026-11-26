//! Arithmetic operators on atomic values: `op:numeric-add` and friends
//! (Functions and Operators 3.1, section 4.2) and unary minus.
//!
//! The evaluator atomizes the operands and passes single values here.
//! `xs:untypedAtomic` operands are cast to `xs:double` first (XPath 3.1,
//! section 3.5). Numbers are promoted to the "higher" of the two types in
//! the order integer, decimal, float, double; integer subtypes give
//! `xs:integer`.
//!
//! Arithmetic on dates, times and durations lives in `temporal`.

use num_bigint::BigInt;
use urdr_xdm::{AtomicType, AtomicValue, Decimal, Integer, Payload, XdmError, XdmResult};
use urdr_xsd_types::{NoPrefixes, cast};

use crate::temporal;

/// An arithmetic operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArithOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `div`
    Div,
    /// `idiv`
    IDiv,
    /// `mod`
    Mod,
}

impl ArithOp {
    /// The operator as written in a query.
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            ArithOp::Add => "+",
            ArithOp::Sub => "-",
            ArithOp::Mul => "*",
            ArithOp::Div => "div",
            ArithOp::IDiv => "idiv",
            ArithOp::Mod => "mod",
        }
    }
}

/// Digits kept after the decimal point of an inexact `xs:decimal`
/// division, beyond those of the operands (at least 18, as XSD requires).
const DIVISION_DIGITS: u32 = 18;

/// A numeric operand after promotion.
enum Num {
    Integer(Integer),
    Decimal(Decimal),
    Float(f32),
    Double(f64),
}

impl Num {
    fn rank(&self) -> u8 {
        match self {
            Num::Integer(_) => 0,
            Num::Decimal(_) => 1,
            Num::Float(_) => 2,
            Num::Double(_) => 3,
        }
    }

    fn of(v: &AtomicValue) -> Option<Num> {
        Some(match v.payload() {
            Payload::Integer(i) => Num::Integer(i.clone()),
            Payload::Decimal(d) => Num::Decimal(d.clone()),
            Payload::Float(f) => Num::Float(*f),
            Payload::Double(d) => Num::Double(*d),
            _ => return None,
        })
    }

    fn to_decimal(&self) -> Decimal {
        match self {
            Num::Integer(i) => Decimal::from(i.clone()),
            Num::Decimal(d) => d.clone(),
            // Not used: floats are never promoted to decimals.
            Num::Float(_) | Num::Double(_) => Decimal::ZERO,
        }
    }

    #[allow(clippy::cast_possible_truncation)] // Promotion to float is lossy by definition.
    fn to_float(&self) -> f32 {
        match self {
            Num::Float(f) => *f,
            Num::Double(d) => *d as f32,
            exact => decimal_to_f64(&exact.to_decimal()) as f32,
        }
    }

    fn to_double(&self) -> f64 {
        match self {
            Num::Float(f) => f64::from(*f),
            Num::Double(d) => *d,
            exact => decimal_to_f64(&exact.to_decimal()),
        }
    }
}

fn decimal_to_f64(d: &Decimal) -> f64 {
    // The canonical string form parses exactly as the nearest double.
    d.to_string().parse().unwrap_or(f64::NAN)
}

fn untyped_to_double(v: &AtomicValue) -> XdmResult<AtomicValue> {
    if v.type_annotation() == AtomicType::UntypedAtomic {
        cast(v, AtomicType::Double, &NoPrefixes)
    } else {
        Ok(v.clone())
    }
}

fn type_error(op: ArithOp, a: &AtomicValue, b: &AtomicValue) -> XdmError {
    XdmError::new(
        "XPTY0004",
        format!(
            "'{}' is not defined for {} and {}",
            op.symbol(),
            a.type_annotation(),
            b.type_annotation()
        ),
    )
}

fn div_by_zero() -> XdmError {
    XdmError::new("FOAR0001", "division by zero")
}

/// `a op b` for single atomic operands, with dates and times that have
/// no timezone taken to be in UTC. See [`arithmetic_with_timezone`].
///
/// # Errors
/// As [`arithmetic_with_timezone`].
pub fn arithmetic(op: ArithOp, a: &AtomicValue, b: &AtomicValue) -> XdmResult<AtomicValue> {
    arithmetic_with_timezone(op, a, b, 0)
}

/// `a op b` for single atomic operands. Dates and times without a
/// timezone take `implicit_timezone` (minutes east of UTC) when one is
/// subtracted from another.
///
/// # Errors
/// `XPTY0004` for operand types the operator does not accept, `FOAR0001`
/// for division by zero, `FOAR0002` for an `idiv` of NaN or infinity or a
/// result out of range, `FODT0001` and `FODT0002` for dates and durations
/// out of range, and `FOCA0005` for a duration multiplied or divided by
/// NaN.
pub fn arithmetic_with_timezone(
    op: ArithOp,
    a: &AtomicValue,
    b: &AtomicValue,
    implicit_timezone: i16,
) -> XdmResult<AtomicValue> {
    // The commonest case, a loop counter or a position: nothing to
    // convert or promote.
    if let (Payload::Integer(i), Payload::Integer(j)) = (a.payload(), b.payload()) {
        return integer_op(op, i, j);
    }
    let a = untyped_to_double(a)?;
    let b = untyped_to_double(b)?;
    let (Some(x), Some(y)) = (Num::of(&a), Num::of(&b)) else {
        if temporal::is_temporal(&a) || temporal::is_temporal(&b) {
            return temporal::arithmetic(op, &a, &b, implicit_timezone);
        }
        return Err(type_error(op, &a, &b));
    };
    match x.rank().max(y.rank()) {
        0 => match (x, y) {
            (Num::Integer(i), Num::Integer(j)) => integer_op(op, &i, &j),
            _ => unreachable_rank(),
        },
        1 => decimal_op(op, &x.to_decimal(), &y.to_decimal()),
        2 => float_op(op, x.to_float(), y.to_float()),
        _ => double_op(op, x.to_double(), y.to_double()),
    }
}

/// Operands of rank 0 are both integers; this cannot happen.
fn unreachable_rank() -> XdmResult<AtomicValue> {
    Err(XdmError::new("FOAR0002", "internal: numeric promotion"))
}

fn integer_op(op: ArithOp, a: &Integer, b: &Integer) -> XdmResult<AtomicValue> {
    Ok(AtomicValue::integer(match op {
        ArithOp::Add => a.add(b),
        ArithOp::Sub => a.sub(b),
        ArithOp::Mul => a.mul(b),
        ArithOp::Div => {
            return decimal_op(op, &Decimal::from(a.clone()), &Decimal::from(b.clone()));
        }
        ArithOp::IDiv | ArithOp::Mod => {
            if b.is_zero() {
                return Err(div_by_zero());
            }
            let (x, y) = (a.to_bigint(), b.to_bigint());
            // BigInt division truncates toward zero and the remainder has
            // the dividend's sign, as `idiv` and `mod` require.
            Integer::from_bigint(if op == ArithOp::IDiv { x / y } else { x % y })
        }
    }))
}

/// `a / b` as a decimal: exact when it terminates, otherwise truncated
/// after [`DIVISION_DIGITS`] more digits than the operands have.
pub(crate) fn decimal_div(a: &Decimal, b: &Decimal) -> XdmResult<Decimal> {
    if b.signum() == 0 {
        return Err(div_by_zero());
    }
    let scale = a.scale().max(b.scale()) + DIVISION_DIGITS;
    // a / b = (am / 10^as) / (bm / 10^bs); scaled by 10^scale:
    // am * 10^(bs + scale) / (bm * 10^as)
    let num = a.mantissa().to_bigint() * pow10(b.scale() + scale);
    let den = b.mantissa().to_bigint() * pow10(a.scale());
    Ok(Decimal::new(Integer::from_bigint(num / den), scale))
}

/// `a / b` as a decimal for `div`: like [`decimal_div`], but an inexact
/// quotient is rounded half to even at its last digit rather than
/// truncated, so that rounding it again to fewer digits gives the right
/// answer (F&O 3.1, section 4.2: implementations may round or truncate).
fn decimal_div_rounded(a: &Decimal, b: &Decimal) -> XdmResult<Decimal> {
    use num_traits::Signed;
    if b.signum() == 0 {
        return Err(div_by_zero());
    }
    let scale = a.scale().max(b.scale()) + DIVISION_DIGITS;
    let num = a.mantissa().to_bigint() * pow10(b.scale() + scale);
    let den = b.mantissa().to_bigint() * pow10(a.scale());
    let (mut q, r) = (&num / &den, &num % &den);
    let twice = r.abs() * 2u8;
    let den_abs = den.abs();
    let up = twice > den_abs || (twice == den_abs && (&q % 2u8) != BigInt::from(0u8));
    if up {
        // Away from zero, in the quotient's direction.
        if (num.sign() == num_bigint::Sign::Minus) != (den.sign() == num_bigint::Sign::Minus) {
            q -= 1u8;
        } else {
            q += 1u8;
        }
    }
    Ok(Decimal::new(Integer::from_bigint(q), scale))
}

fn pow10(n: u32) -> BigInt {
    num_traits::pow(BigInt::from(10u8), n as usize)
}

/// The integer part of a decimal, truncated toward zero.
fn truncate(d: &Decimal) -> Integer {
    Integer::from_bigint(d.mantissa().to_bigint() / pow10(d.scale()))
}

fn decimal_op(op: ArithOp, a: &Decimal, b: &Decimal) -> XdmResult<AtomicValue> {
    Ok(match op {
        ArithOp::Add => AtomicValue::decimal(a.add(b)),
        ArithOp::Sub => AtomicValue::decimal(a.sub(b)),
        ArithOp::Mul => AtomicValue::decimal(a.mul(b)),
        ArithOp::Div => AtomicValue::decimal(decimal_div_rounded(a, b)?),
        ArithOp::IDiv => AtomicValue::integer(truncate(&decimal_div(a, b)?)),
        ArithOp::Mod => {
            let q = Decimal::from(truncate(&decimal_div(a, b)?));
            AtomicValue::decimal(a.sub(&b.mul(&q)))
        }
    })
}

/// `idiv` on floating-point operands: the truncated quotient as an integer.
fn float_idiv(a: f64, b: f64) -> XdmResult<AtomicValue> {
    if b == 0.0 {
        return Err(div_by_zero());
    }
    if a.is_nan() || b.is_nan() || a.is_infinite() {
        return Err(XdmError::new(
            "FOAR0002",
            "idiv of NaN or infinity has no integer result",
        ));
    }
    let q = (a / b).trunc();
    let d = Decimal::from_f64_exact(q)
        .ok_or_else(|| XdmError::new("FOAR0002", "idiv result out of range"))?;
    Ok(AtomicValue::integer(truncate(&d)))
}

fn float_op(op: ArithOp, a: f32, b: f32) -> XdmResult<AtomicValue> {
    Ok(AtomicValue::float(match op {
        ArithOp::Add => a + b,
        ArithOp::Sub => a - b,
        ArithOp::Mul => a * b,
        ArithOp::Div => a / b,
        ArithOp::Mod => a % b,
        ArithOp::IDiv => return float_idiv(f64::from(a), f64::from(b)),
    }))
}

fn double_op(op: ArithOp, a: f64, b: f64) -> XdmResult<AtomicValue> {
    Ok(AtomicValue::double(match op {
        ArithOp::Add => a + b,
        ArithOp::Sub => a - b,
        ArithOp::Mul => a * b,
        ArithOp::Div => a / b,
        ArithOp::Mod => a % b,
        ArithOp::IDiv => return float_idiv(a, b),
    }))
}

/// Unary minus (`negate`) or plus on one atomic value. Untyped values are
/// cast to `xs:double`; the result keeps the operand's primitive numeric
/// type.
///
/// # Errors
/// `XPTY0004` for a value that is not a number, durations included.
pub fn unary(negate: bool, v: &AtomicValue) -> XdmResult<AtomicValue> {
    let v = untyped_to_double(v)?;
    let Some(n) = Num::of(&v) else {
        return Err(XdmError::new(
            "XPTY0004",
            format!(
                "unary {} is not defined for {}",
                if negate { "minus" } else { "plus" },
                v.type_annotation()
            ),
        ));
    };
    if !negate {
        // Unary plus keeps the value, but promotes integer subtypes.
        return Ok(match n {
            Num::Integer(i) => AtomicValue::integer(i),
            _ => v,
        });
    }
    Ok(match n {
        Num::Integer(i) => AtomicValue::integer(i.neg()),
        Num::Decimal(d) => AtomicValue::decimal(d.neg()),
        Num::Float(f) => AtomicValue::float(-f),
        Num::Double(d) => AtomicValue::double(-d),
    })
}

/// The `xs:integer` value of an atomic value that is an integer (for range
/// expressions), if it is one and fits in an `i64`.
#[must_use]
pub fn as_i64(v: &AtomicValue) -> Option<i64> {
    match v.payload() {
        Payload::Integer(i) => i.to_i64(),
        _ => None,
    }
}
