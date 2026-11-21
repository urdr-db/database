//! `fn:format-number` (Functions and Operators 3.1, section 4.7).
//!
//! A picture such as `#,##0.00` or `0.###e0` says how many digits to show
//! on each side of the decimal separator, where to put grouping
//! separators, whether to scale by a percent or per-mille sign, and what
//! text goes before and after the number. The characters that play each
//! role come from a decimal format ([`DecimalFormat`]): the default one, or
//! one the query declares with `declare decimal-format`.
//!
//! Integers and decimals are formatted from their exact digits. Doubles
//! and floats are scaled by a percent or per-mille sign in their own type
//! (so `1e308` as a percentage is infinite), then formatted from the
//! shortest digits that identify them. Rounding is half to even.

use urdr_xdm::{AtomicType, AtomicValue, Payload, Sequence, XdmError, XdmResult};

/// The characters and strings of one decimal format (XQuery 3.1, section
/// 4.10, and Functions and Operators 3.1, section 4.7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecimalFormat {
    /// `decimal-separator`.
    pub decimal_separator: char,
    /// `grouping-separator`.
    pub grouping_separator: char,
    /// `exponent-separator`.
    pub exponent_separator: char,
    /// `infinity`.
    pub infinity: String,
    /// `minus-sign`.
    pub minus_sign: char,
    /// `NaN`.
    pub nan: String,
    /// `percent`.
    pub percent: char,
    /// `per-mille`.
    pub per_mille: char,
    /// `zero-digit`: the zero of the digit family used.
    pub zero_digit: char,
    /// `digit`: the optional-digit sign.
    pub digit: char,
    /// `pattern-separator`.
    pub pattern_separator: char,
    /// Whether a picture may have an exponent, as from version 3.1. Without
    /// it the exponent separator is an ordinary passive character, as in
    /// 3.0, so `9.99e9` is an invalid picture (`FODF1310`).
    pub exponents: bool,
}

impl Default for DecimalFormat {
    fn default() -> Self {
        Self {
            decimal_separator: '.',
            grouping_separator: ',',
            exponent_separator: 'e',
            infinity: "Infinity".into(),
            minus_sign: '-',
            nan: "NaN".into(),
            percent: '%',
            per_mille: '\u{2030}',
            zero_digit: '0',
            digit: '#',
            pattern_separator: ';',
            exponents: true,
        }
    }
}

impl DecimalFormat {
    /// The default format with the properties of a `declare
    /// decimal-format` applied, as `(name, value)` pairs.
    ///
    /// # Errors
    /// `XQST0097` for a property value that is not a single character
    /// where one is needed; unknown property names are ignored (the
    /// analyzer rejects them).
    pub fn with_properties<'a>(
        properties: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> XdmResult<Self> {
        let mut f = Self::default();
        for (name, value) in properties {
            let one = || {
                let mut chars = value.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Ok(c),
                    _ => Err(XdmError::new(
                        "XQST0097",
                        format!("the decimal-format property {name} must be one character"),
                    )),
                }
            };
            match name {
                "decimal-separator" => f.decimal_separator = one()?,
                "grouping-separator" => f.grouping_separator = one()?,
                "exponent-separator" => f.exponent_separator = one()?,
                "infinity" => f.infinity = value.to_owned(),
                "minus-sign" => f.minus_sign = one()?,
                "NaN" => f.nan = value.to_owned(),
                "percent" => f.percent = one()?,
                "per-mille" => f.per_mille = one()?,
                "zero-digit" => f.zero_digit = one()?,
                "digit" => f.digit = one()?,
                "pattern-separator" => f.pattern_separator = one()?,
                _ => {}
            }
        }
        Ok(f)
    }

    /// The digit `d` (0 to 9) of this format's digit family.
    fn digit_char(&self, d: u8) -> char {
        char::from_u32(u32::from(self.zero_digit) + u32::from(d)).unwrap_or('?')
    }

    /// The value of `c` if it is a digit of this format's family.
    fn digit_value(&self, c: char) -> Option<u8> {
        let offset = u32::from(c).checked_sub(u32::from(self.zero_digit))?;
        u8::try_from(offset).ok().filter(|d| *d < 10)
    }

    fn is_active(&self, c: char) -> bool {
        c == self.decimal_separator
            || c == self.grouping_separator
            || c == self.digit
            || c == self.pattern_separator
            || self.digit_value(c).is_some()
    }
}

fn picture_error(message: impl Into<String>) -> XdmError {
    XdmError::new("FODF1310", message)
}

/// One analysed sub-picture.
#[derive(Debug, Default)]
struct SubPicture {
    prefix: String,
    suffix: String,
    /// Grouping positions in the integer part, counted from the right.
    integer_groups: Vec<usize>,
    /// The interval when the integer groups are regular.
    regular: Option<usize>,
    min_integer: usize,
    scaling: usize,
    fraction_groups: Vec<usize>,
    min_fraction: usize,
    max_fraction: usize,
    /// `Some(min_exponent_size)` when the picture has an exponent.
    exponent: Option<usize>,
    /// 2 for percent, 3 for per-mille.
    shift: i32,
}

#[allow(clippy::too_many_lines)] // The rules of sections 4.7.3 and 4.7.4.
fn analyse(picture: &[char], f: &DecimalFormat) -> XdmResult<SubPicture> {
    // Which characters are active: the exponent separator counts only
    // between two active characters.
    let mut active: Vec<bool> = picture.iter().map(|c| f.is_active(*c)).collect();
    let mut exponent_at = None;
    for i in 0..picture.len() {
        if f.exponents
            && picture[i] == f.exponent_separator
            && !active[i]
            && active[..i].iter().any(|a| *a)
            && picture.get(i + 1).is_some_and(|c| f.is_active(*c))
        {
            if exponent_at.is_some() {
                return Err(picture_error("the picture has two exponent separators"));
            }
            exponent_at = Some(i);
            active[i] = true;
        }
    }
    let first = active.iter().position(|a| *a);
    let last = active.iter().rposition(|a| *a);
    let (Some(first), Some(last)) = (first, last) else {
        return Err(picture_error("the picture has no digits"));
    };
    let mut p = SubPicture {
        prefix: picture[..first].iter().collect(),
        suffix: picture[last + 1..].iter().collect(),
        ..SubPicture::default()
    };
    if active[first..=last].iter().any(|a| !a) {
        return Err(picture_error(
            "a passive character appears between active characters",
        ));
    }
    let percents = picture.iter().filter(|c| **c == f.percent).count();
    let per_milles = picture.iter().filter(|c| **c == f.per_mille).count();
    if percents + per_milles > 1 {
        return Err(picture_error("more than one percent or per-mille sign"));
    }
    p.shift = if percents == 1 {
        2
    } else if per_milles == 1 {
        3
    } else {
        0
    };
    if exponent_at.is_some() && p.shift != 0 {
        return Err(picture_error(
            "a picture with an exponent cannot have a percent or per-mille sign",
        ));
    }
    let body = &picture[first..=last];
    let (mantissa, exponent) = match exponent_at.map(|e| e - first) {
        Some(e) => (&body[..e], Some(&body[e + 1..])),
        None => (body, None),
    };
    if mantissa
        .iter()
        .filter(|c| **c == f.decimal_separator)
        .count()
        > 1
    {
        return Err(picture_error("more than one decimal separator"));
    }
    let point = mantissa.iter().position(|c| *c == f.decimal_separator);
    let (integer, fraction) = match point {
        Some(i) => (&mantissa[..i], &mantissa[i + 1..]),
        None => (mantissa, &[][..]),
    };
    if !mantissa
        .iter()
        .any(|c| *c == f.digit || f.digit_value(*c).is_some())
    {
        return Err(picture_error("the picture has no digit signs"));
    }
    // Grouping separators may not touch the decimal separator, end the
    // integer part, or come in pairs.
    let g = f.grouping_separator;
    if integer.last() == Some(&g) || fraction.first() == Some(&g) {
        return Err(picture_error(
            "a grouping separator cannot be next to the decimal separator",
        ));
    }
    if mantissa.windows(2).any(|w| w[0] == g && w[1] == g) {
        return Err(picture_error("two grouping separators are adjacent"));
    }
    // Integer part: no optional digit after a decimal digit.
    let mut seen_digit = false;
    for c in integer {
        if f.digit_value(*c).is_some() {
            seen_digit = true;
        } else if *c == f.digit && seen_digit {
            return Err(picture_error(
                "an optional digit follows a decimal digit in the integer part",
            ));
        }
    }
    // Fractional part: no decimal digit after an optional digit.
    let mut seen_optional = false;
    for c in fraction {
        if *c == f.digit {
            seen_optional = true;
        } else if f.digit_value(*c).is_some() && seen_optional {
            return Err(picture_error(
                "a decimal digit follows an optional digit in the fractional part",
            ));
        }
    }
    if let Some(exp) = exponent
        && (exp.is_empty() || exp.iter().any(|c| f.digit_value(*c).is_none()))
    {
        return Err(picture_error(
            "the exponent may contain only decimal digits",
        ));
    }

    // Grouping positions.
    let mut digits_right = 0;
    for c in integer.iter().rev() {
        if *c == g {
            p.integer_groups.push(digits_right);
        } else {
            digits_right += 1;
        }
    }
    p.integer_groups.sort_unstable();
    if let Some(&n) = p.integer_groups.first()
        && n > 0
    {
        // Regular: the positions are N, 2N, 3N, ... and the digit signs
        // left of the leftmost separator are no more than N.
        let regular = p
            .integer_groups
            .iter()
            .enumerate()
            .all(|(i, pos)| *pos == n * (i + 1));
        let leftmost = p.integer_groups.last().copied().unwrap_or(0);
        if regular && digits_right - leftmost <= n {
            p.regular = Some(n);
        }
    }
    let mut digits_left = 0;
    for c in fraction {
        if *c == g {
            p.fraction_groups.push(digits_left);
        } else {
            digits_left += 1;
        }
    }
    p.min_integer = integer
        .iter()
        .filter(|c| f.digit_value(**c).is_some())
        .count();
    p.scaling = p.min_integer;
    if p.min_integer == 0 && point.is_none() && exponent.is_none() {
        p.min_integer = 1;
    }
    p.min_fraction = fraction
        .iter()
        .filter(|c| f.digit_value(**c).is_some())
        .count();
    p.max_fraction = fraction
        .iter()
        .filter(|c| **c == f.digit || f.digit_value(**c).is_some())
        .count();
    if p.min_integer == 0 && p.max_fraction == 0 {
        if exponent.is_some() {
            p.min_fraction = 1;
            p.max_fraction = p.max_fraction.max(1);
        } else {
            p.min_integer = 1;
        }
    }
    if exponent.is_some() && p.min_integer == 0 && integer.contains(&f.digit) {
        p.min_integer = 1;
    }
    if p.min_integer == 0 && p.min_fraction == 0 {
        p.min_fraction = 1;
    }
    p.exponent = exponent.map(<[char]>::len);
    Ok(p)
}

/// A non-negative decimal number as digits: the value is
/// `0.d1 d2 d3 ... × 10^exp`. No leading or trailing zeros; no digits for
/// zero.
#[derive(Debug, Clone)]
struct Digits {
    d: Vec<u8>,
    exp: i64,
}

impl Digits {
    /// Reads a plain decimal string such as `123.45` (sign ignored).
    fn parse(s: &str) -> Self {
        let s = s.trim_start_matches(['-', '+']);
        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
        let mut d: Vec<u8> = int
            .bytes()
            .chain(frac.bytes())
            .filter(u8::is_ascii_digit)
            .map(|b| b - b'0')
            .collect();
        let mut exp = i64::try_from(int.len()).unwrap_or(0);
        let leading = d.iter().take_while(|x| **x == 0).count();
        d.drain(..leading);
        exp -= i64::try_from(leading).unwrap_or(0);
        while d.last() == Some(&0) {
            d.pop();
        }
        if d.is_empty() {
            exp = 0;
        }
        Self { d, exp }
    }

    fn is_zero(&self) -> bool {
        self.d.is_empty()
    }

    /// Rounds half to even, keeping `places` digits after the point.
    fn round(&mut self, places: usize) {
        let keep = self.exp + i64::try_from(places).unwrap_or(i64::MAX);
        let Ok(keep) = usize::try_from(keep) else {
            // Every digit is below the last place kept: well under half.
            *self = Self {
                d: Vec::new(),
                exp: 0,
            };
            return;
        };
        if keep >= self.d.len() {
            return;
        }
        let first_dropped = self.d[keep];
        let rest_nonzero = self.d[keep + 1..].iter().any(|x| *x != 0);
        let last_kept_odd = keep > 0 && self.d[keep - 1] % 2 == 1;
        let up = first_dropped > 5 || (first_dropped == 5 && (rest_nonzero || last_kept_odd));
        self.d.truncate(keep);
        if up {
            let mut i = keep;
            loop {
                if i == 0 {
                    self.d.insert(0, 1);
                    self.exp += 1;
                    break;
                }
                i -= 1;
                if self.d[i] == 9 {
                    self.d[i] = 0;
                } else {
                    self.d[i] += 1;
                    break;
                }
            }
        }
        while self.d.last() == Some(&0) {
            self.d.pop();
        }
        if self.d.is_empty() {
            self.exp = 0;
        }
    }

    /// The digits before the point.
    fn integer(&self) -> Vec<u8> {
        let n = usize::try_from(self.exp).unwrap_or(0);
        (0..n)
            .map(|i| self.d.get(i).copied().unwrap_or(0))
            .collect()
    }

    /// The digits after the point, without trailing zeros.
    fn fraction(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.exp < 0 {
            out.extend(std::iter::repeat_n(
                0,
                usize::try_from(-self.exp).unwrap_or(0),
            ));
            out.extend(&self.d);
        } else {
            let n = usize::try_from(self.exp).unwrap_or(0);
            if n < self.d.len() {
                out.extend(&self.d[n..]);
            }
        }
        out
    }
}

/// A number to format.
enum Number {
    Double(f64),
    Float(f32),
    /// An integer or decimal: its sign and digits.
    Exact(bool, Digits),
}

impl Number {
    fn is_nan(&self) -> bool {
        match self {
            Number::Double(x) => x.is_nan(),
            Number::Float(x) => x.is_nan(),
            Number::Exact(..) => false,
        }
    }

    fn is_negative(&self) -> bool {
        match self {
            Number::Double(x) => x.is_sign_negative(),
            Number::Float(x) => x.is_sign_negative(),
            Number::Exact(negative, _) => *negative,
        }
    }

    /// Multiplied by `10^shift`: (infinite, digits of the absolute value).
    fn scaled(self, shift: i32) -> (bool, Digits) {
        match self {
            Number::Double(x) => {
                let x = (x * 10f64.powi(shift)).abs();
                (x.is_infinite(), Digits::parse(&format!("{x}")))
            }
            Number::Float(x) => {
                let x = (x * 10f32.powi(shift)).abs();
                (x.is_infinite(), Digits::parse(&format!("{x}")))
            }
            Number::Exact(_, mut d) => {
                if !d.is_zero() {
                    d.exp += i64::from(shift);
                }
                (false, d)
            }
        }
    }
}

/// The value to format; `None` for the empty sequence.
fn number(value: Option<&AtomicValue>) -> XdmResult<Option<Number>> {
    let Some(v) = value else {
        return Ok(None);
    };
    Ok(Some(match v.payload() {
        Payload::Double(x) => Number::Double(*x),
        Payload::Float(x) => Number::Float(*x),
        Payload::Integer(_) | Payload::Decimal(_) => {
            let text = urdr_xsd_types::to_string(v);
            Number::Exact(text.starts_with('-'), Digits::parse(&text))
        }
        _ if v.type_annotation() == AtomicType::UntypedAtomic => {
            let d = urdr_xsd_types::cast(v, AtomicType::Double, &urdr_xsd_types::NoPrefixes)?;
            return number(Some(&d));
        }
        _ => {
            return Err(XdmError::new(
                "XPTY0004",
                "format-number needs a numeric value",
            ));
        }
    }))
}

/// `fn:format-number` with the default decimal format; a decimal-format
/// name is `FODF1280` here, as only the evaluator knows the query's
/// declared formats.
pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local != "format-number" {
        return None;
    }
    Some((|| {
        if let Some(name) = args.get(2)
            && let Some(name) = super::opt_string(name)?
        {
            return Err(XdmError::new(
                "FODF1280",
                format!("there is no decimal format named '{name}'"),
            ));
        }
        let value = super::opt_atomic(&args[0])?;
        let picture = super::required_string(&args[1])?;
        format_number(value.as_ref(), &picture, &DecimalFormat::default()).map(super::string)
    })())
}

/// Formats `value` (the empty sequence when `None`, which shows as NaN)
/// with `picture` and the decimal format `f`.
///
/// # Errors
/// `XPTY0004` for a value that is not numeric (checked first), then
/// `FODF1310` for an invalid picture.
pub fn format_number(
    value: Option<&AtomicValue>,
    picture: &str,
    f: &DecimalFormat,
) -> XdmResult<String> {
    let value = number(value)?;
    let chars: Vec<char> = picture.chars().collect();
    let parts: Vec<&[char]> = chars.split(|c| *c == f.pattern_separator).collect();
    if parts.len() > 2 {
        return Err(picture_error("the picture has more than two sub-pictures"));
    }
    let positive = analyse(parts[0], f)?;
    let negative = parts.get(1).map(|p| analyse(p, f)).transpose()?;
    let value = match value {
        Some(v) if !v.is_nan() => v,
        _ => return Ok(f.nan.clone()),
    };
    let (pic, prefix) = match (&negative, value.is_negative()) {
        (Some(n), true) => (n, n.prefix.clone()),
        (None, true) => (&positive, format!("{}{}", f.minus_sign, positive.prefix)),
        (_, false) => (&positive, positive.prefix.clone()),
    };
    let (infinite, mut digits) = value.scaled(pic.shift);
    if infinite {
        return Ok(format!("{prefix}{}{}", f.infinity, pic.suffix));
    }
    let mut exponent = 0i64;
    if pic.exponent.is_some() && !digits.is_zero() {
        // The mantissa has `scaling` digits before the point. Rounding
        // may carry into one more (0.99 to 1.0), which is kept as is.
        let scaling = i64::try_from(pic.scaling).unwrap_or(0);
        exponent = digits.exp - scaling;
        digits.exp = scaling;
    }
    digits.round(pic.max_fraction);

    let mut integer = digits.integer();
    while integer.len() > 1 && integer[0] == 0 {
        integer.remove(0);
    }
    if integer == [0] {
        integer.clear();
    }
    while integer.len() < pic.min_integer {
        integer.insert(0, 0);
    }
    let mut fraction = digits.fraction();
    fraction.truncate(pic.max_fraction);
    while fraction.len() > pic.min_fraction && fraction.last() == Some(&0) {
        fraction.pop();
    }
    while fraction.len() < pic.min_fraction {
        fraction.push(0);
    }

    let mut out = prefix;
    // The integer part with its grouping separators.
    let n = integer.len();
    for (i, d) in integer.iter().enumerate() {
        out.push(f.digit_char(*d));
        let right = n - i - 1;
        if right > 0 {
            let group = match pic.regular {
                Some(g) => right % g == 0,
                None => pic.integer_groups.contains(&right),
            };
            if group {
                out.push(f.grouping_separator);
            }
        }
    }
    if !fraction.is_empty() {
        out.push(f.decimal_separator);
        for (i, d) in fraction.iter().enumerate() {
            if i > 0 && pic.fraction_groups.contains(&i) {
                out.push(f.grouping_separator);
            }
            out.push(f.digit_char(*d));
        }
    }
    if let Some(min) = pic.exponent {
        out.push(f.exponent_separator);
        if exponent < 0 {
            out.push(f.minus_sign);
        }
        let e = exponent.unsigned_abs().to_string();
        for _ in e.len()..min {
            out.push(f.digit_char(0));
        }
        for b in e.bytes() {
            out.push(f.digit_char(b - b'0'));
        }
    }
    out.push_str(&pic.suffix);
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn fmt(v: f64, p: &str) -> String {
        format_number(Some(&AtomicValue::double(v)), p, &DecimalFormat::default()).unwrap()
    }

    #[test]
    fn pictures() {
        assert_eq!(fmt(12345.678, "#,##0.00"), "12,345.68");
        assert_eq!(fmt(0.07, "0%"), "7%");
        assert_eq!(fmt(-3.0, "0"), "-3");
        assert_eq!(fmt(-3.0, "0;(0)"), "(3)");
        assert_eq!(fmt(0.5, "#"), "0");
        assert_eq!(fmt(2.5, "0"), "2");
        assert_eq!(fmt(1234.5, "0.###e0"), "1.234e3");
        assert_eq!(fmt(0.0001, "0.0e00"), "1.0e-04");
        assert_eq!(fmt(0.999_999_99, "0.0e0"), "10.0e-1");
        assert_eq!(fmt(f64::NAN, "0"), "NaN");
        assert_eq!(fmt(f64::INFINITY, "0"), "Infinity");
        assert_eq!(fmt(1e308, "0%"), "Infinity%");
        assert_eq!(fmt(1_234_567.0, "#,###,##0"), "1,234,567");
        assert_eq!(fmt(0.25, ".00"), ".25");
    }

    #[test]
    fn invalid_pictures() {
        for p in ["", "#.#.#", "#,.0", "0#", "#.0#0", "0;0;0", "%0%"] {
            let r = format_number(
                Some(&AtomicValue::double(1.0)),
                p,
                &DecimalFormat::default(),
            );
            assert_eq!(r.unwrap_err().code(), "FODF1310", "{p}");
        }
    }

    #[test]
    fn the_value_is_checked_first() {
        let r = format_number(
            Some(&AtomicValue::string("abc")),
            "0.0.0",
            &DecimalFormat::default(),
        );
        assert_eq!(r.unwrap_err().code(), "XPTY0004");
    }
}
