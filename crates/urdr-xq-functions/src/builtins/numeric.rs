//! Functions on numbers (Functions and Operators 3.1, section 4.4 and 4.8)
//! and the `math` namespace.

use num_bigint::BigInt;
use urdr_xdm::{AtomicType, AtomicValue, Decimal, Integer, Payload, Sequence, XdmResult};
use urdr_xsd_types::{NoPrefixes, cast};

use super::{opt, opt_atomic, opt_numeric, required_double, required_integer, to_double};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    Some(match local {
        "abs" => unary(&args[0], abs),
        "floor" => unary(&args[0], |a| rounded(a, 0, Mode::Floor)),
        "ceiling" => unary(&args[0], |a| rounded(a, 0, Mode::Ceiling)),
        "round" => round(args, Mode::HalfUp),
        "round-half-to-even" => round(args, Mode::HalfEven),
        "number" => number(&args[0]),
        _ => return None,
    })
}

fn unary(arg: &Sequence, f: impl Fn(&AtomicValue) -> AtomicValue) -> XdmResult<Sequence> {
    Ok(opt(opt_numeric(arg)?.map(|a| f(&a))))
}

fn abs(a: &AtomicValue) -> AtomicValue {
    match a.payload() {
        Payload::Integer(i) if i.signum() < 0 => AtomicValue::integer(i.neg()),
        Payload::Integer(i) => AtomicValue::integer(i.clone()),
        Payload::Decimal(d) if d.signum() < 0 => AtomicValue::decimal(d.neg()),
        Payload::Float(f) => AtomicValue::float(f.abs()),
        Payload::Double(d) => AtomicValue::double(d.abs()),
        _ => a.clone(),
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Floor,
    Ceiling,
    HalfUp,
    HalfEven,
}

fn round(args: &[Sequence], mode: Mode) -> XdmResult<Sequence> {
    let precision = match args.get(1) {
        Some(p) => required_integer(p)?,
        None => 0,
    };
    unary(&args[0], |a| rounded(a, precision, mode))
}

/// Rounds `m / 10^scale` to `precision` digits after the point.
fn round_scaled(m: &BigInt, scale: u32, precision: i64, mode: Mode) -> (BigInt, u32) {
    let shift = i64::from(scale) - precision;
    if shift <= 0 {
        return (m.clone(), scale);
    }
    let factor = BigInt::from(10).pow(u32::try_from(shift).unwrap_or(u32::MAX));
    let mut q = m / &factor;
    let mut r = m % &factor;
    if r < BigInt::ZERO {
        q -= 1;
        r += &factor;
    }
    let twice = &r * 2;
    let up = match mode {
        Mode::Floor => false,
        Mode::Ceiling => r > BigInt::ZERO,
        Mode::HalfUp => twice >= factor,
        Mode::HalfEven => twice > factor || (twice == factor && &q % 2 != BigInt::ZERO),
    };
    if up {
        q += 1;
    }
    if precision >= 0 {
        (q, u32::try_from(precision).unwrap_or(0))
    } else {
        let back = BigInt::from(10).pow(u32::try_from(-precision).unwrap_or(u32::MAX));
        (q * back, 0)
    }
}

fn round_decimal(d: &Decimal, precision: i64, mode: Mode) -> Decimal {
    let (m, s) = round_scaled(&d.mantissa().to_bigint(), d.scale(), precision, mode);
    Decimal::new(Integer::from_bigint(m), s)
}

fn round_double(x: f64, precision: i64, mode: Mode) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let r = if precision == 0 {
        match mode {
            Mode::Floor => x.floor(),
            Mode::Ceiling => x.ceil(),
            Mode::HalfUp => (x + 0.5).floor(),
            Mode::HalfEven => x.round_ties_even(),
        }
    } else {
        // Round the exact value of the binary number, so 0.15e0, which
        // is a little less than 0.15, rounds down.
        match Decimal::from_f64_exact(x) {
            Some(d) => round_decimal(&d, precision, mode)
                .to_string()
                .parse()
                .unwrap_or(x),
            None => x,
        }
    };
    // Rounding keeps the sign of a negative number that becomes zero.
    if r == 0.0 && x < 0.0 { -0.0 } else { r }
}

fn rounded(a: &AtomicValue, precision: i64, mode: Mode) -> AtomicValue {
    match a.payload() {
        Payload::Integer(i) => {
            let (m, _) = round_scaled(&i.to_bigint(), 0, precision, mode);
            AtomicValue::integer(Integer::from_bigint(m))
        }
        Payload::Decimal(d) => AtomicValue::decimal(round_decimal(d, precision, mode)),
        #[allow(clippy::cast_possible_truncation)] // Rounding a float stays in range.
        Payload::Float(f) => {
            AtomicValue::float(round_double(f64::from(*f), precision, mode) as f32)
        }
        Payload::Double(d) => AtomicValue::double(round_double(*d, precision, mode)),
        _ => a.clone(),
    }
}

fn number(arg: &Sequence) -> XdmResult<Sequence> {
    let d = match opt_atomic(arg) {
        Ok(Some(a)) => match cast(&a, AtomicType::Double, &NoPrefixes) {
            Ok(d) => to_double(&d),
            Err(_) => f64::NAN,
        },
        Ok(None) => f64::NAN,
        // Atomizing the argument can fail (a map or function item, or an
        // element with element-only content); that error is raised.
        Err(e) => return Err(e),
    };
    Ok(Sequence::one(AtomicValue::double(d)))
}

/// Functions in the `math` namespace.
pub(super) fn math(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local == "pi" {
        return Some(Ok(Sequence::one(AtomicValue::double(std::f64::consts::PI))));
    }
    let f: fn(f64) -> f64 = match local {
        "sqrt" => f64::sqrt,
        "sin" => f64::sin,
        "cos" => f64::cos,
        "tan" => f64::tan,
        "asin" => f64::asin,
        "acos" => f64::acos,
        "atan" => f64::atan,
        "exp" => f64::exp,
        "exp10" => |x| 10f64.powf(x),
        "log" => f64::ln,
        "log10" => f64::log10,
        "atan2" => {
            return Some(
                required_double(&args[0])
                    .and_then(|y| Ok((y, required_double(&args[1])?)))
                    .map(|(y, x)| Sequence::one(AtomicValue::double(y.atan2(x)))),
            );
        }
        "pow" => return Some(pow(args)),
        _ => return None,
    };
    Some(opt_numeric(&args[0]).map(|a| opt(a.map(|a| AtomicValue::double(f(to_double(&a)))))))
}

fn pow(args: &[Sequence]) -> XdmResult<Sequence> {
    let Some(x) = opt_numeric(&args[0])? else {
        return Ok(Sequence::empty());
    };
    let x = to_double(&x);
    let y = required_double(&args[1])?;
    // pow(-1, ±INF) and pow(1, anything) are 1 (IEEE 754-2008 pow).
    let r = if x.abs() == 1.0 && y.is_infinite() {
        1.0
    } else {
        x.powf(y)
    };
    Ok(Sequence::one(AtomicValue::double(r)))
}
