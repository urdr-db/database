//! `urdr:format-numbers`, the number to string conversion of `xsl:number`
//! (XSLT 3.0, section 12.4).

use std::cell::OnceCell;
use std::rc::Rc;

use urdr_xdm::{AtomicType, Item, Payload, Sequence, XdmError, XdmResult};
use urdr_xsd_regex::Regex;
use urdr_xsd_types::{NoPrefixes, parse};

use super::picture::{WordLang, format_integer};
use super::{string, string_or_empty, type_error};

/// A grouping size above this groups nothing: no number written has as
/// many digits.
const LARGEST_GROUP: u64 = 1_000_000;

thread_local! {
    /// The format tokens of a format string (maximal runs of letters and
    /// digits), and a token made of decimal digits only.
    static PATTERNS: OnceCell<Option<(Rc<Regex>, Rc<Regex>)>> = const { OnceCell::new() };
}

fn patterns() -> XdmResult<(Rc<Regex>, Rc<Regex>)> {
    PATTERNS
        .with(|p| {
            p.get_or_init(|| {
                // Through the patterns every thread shares: a thread
                // started for part of a query does not compile them
                // again.
                let pattern = |text: &str| super::strings::compiled(&text.into(), &"".into()).ok();
                let tokens = pattern(r"[\p{Nd}\p{Nl}\p{No}\p{L}]+")?;
                let digits = pattern(r"^\p{Nd}+$")?;
                Some((tokens, digits))
            })
            .clone()
        })
        .ok_or_else(|| XdmError::new("FOER0000", "the format tokens of xsl:number cannot be read"))
}

/// `urdr:format-numbers($numbers as xs:integer*, $format as xs:string?,
/// $lang as xs:string?, $ordinal as xs:string?, $grouping-separator as
/// xs:string?, $grouping-size as xs:string?) as xs:string`: the numbers
/// written as `xsl:number` writes them, with the effective values of its
/// attributes (an absent one is the empty sequence or `""`).
///
/// The format string is split into format tokens (runs of letters and
/// digits) and the punctuation around them. The first number takes the
/// first token and each later number the next, the last token serving
/// the rest; a format without a token uses `1`. What precedes the first
/// token is written before the numbers and what follows the last after
/// them, a format without a token on both sides; the punctuation before
/// a token separates its number from the one before, the last such
/// separator (`.` when there is none) serving the rest. A token of
/// decimal digits is written with `$grouping-separator` between groups
/// of `$grouping-size` digits when both are given. `$ordinal` asks for
/// ordinal numbering (`yes`, or the name of a variant). A token
/// `fn:format-integer` does not accept is replaced by `1`.
///
/// # Errors
/// `XTDE0030` when `$lang` is not a language code, `FORG0001` when
/// `$grouping-size` is not an integer.
pub(super) fn format_numbers(args: &[Sequence]) -> XdmResult<Sequence> {
    let format = string_or_empty(&args[1])?;
    let lang = string_or_empty(&args[2])?;
    let ordinal = string_or_empty(&args[3])?;
    let separator = string_or_empty(&args[4])?;
    let size = string_or_empty(&args[5])?;

    let (token_pattern, digits_pattern) = patterns()?;
    let regex = |e: urdr_xsd_regex::RegexError| XdmError::new(e.code(), e.message());
    let found: Vec<(usize, usize)> = token_pattern
        .matches(&format)
        .map_err(regex)?
        .iter()
        .filter_map(|m| m.groups.first().copied().flatten())
        .collect();
    let (prefix, suffix) = match (found.first(), found.last()) {
        (Some(first), Some(last)) => (&format[..first.0], &format[last.1..]),
        _ => (&*format, &*format),
    };
    let tokens: Vec<&str> = if found.is_empty() {
        vec!["1"]
    } else {
        found.iter().map(|&(s, e)| &format[s..e]).collect()
    };
    let separators: Vec<&str> = found.windows(2).map(|w| &format[w[0].1..w[1].0]).collect();

    let modifier = match &*ordinal {
        "" | "no" | "false" | "0" => String::new(),
        "yes" | "true" | "1" => ";o".to_owned(),
        variant => format!(";o({variant})"),
    };
    let size = size.split_whitespace().collect::<Vec<_>>().join(" ");
    let size = if size.is_empty() {
        0
    } else {
        match parse(AtomicType::Integer, &size, &NoPrefixes)?.payload() {
            Payload::Integer(i) if i.signum() > 0 => {
                u64::try_from(i.to_bigint()).unwrap_or(u64::MAX)
            }
            _ => 0,
        }
    };
    let words = if lang.is_empty() {
        WordLang::English
    } else if parse(AtomicType::Language, &lang, &NoPrefixes).is_ok() {
        WordLang::of(&lang).unwrap_or(WordLang::English)
    } else {
        return Err(XdmError::new(
            "XTDE0030",
            format!("xsl:number lang {lang} is not a language code"),
        ));
    };

    // The picture of each token, made when a number first uses it.
    let mut pictures: Vec<Option<String>> = vec![None; tokens.len()];
    let mut out = String::from(prefix);
    for (at, item) in args[0].iter().enumerate() {
        let number = match item {
            Item::Atomic(a) => match a.payload() {
                Payload::Integer(i) => i.to_bigint(),
                _ => return Err(type_error("expected integers")),
            },
            _ => return Err(type_error("expected integers")),
        };
        if at > 0 {
            out.push_str(
                separators
                    .get(at - 1)
                    .or(separators.last())
                    .copied()
                    .unwrap_or("."),
            );
        }
        let t = at.min(tokens.len() - 1);
        let picture = match &mut pictures[t] {
            Some(p) => p,
            slot => {
                let token = tokens[t];
                let grouped = size > 0
                    && size <= LARGEST_GROUP
                    && !separator.is_empty()
                    && digits_pattern.is_match(token).map_err(regex)?;
                let mut p = if grouped {
                    grouped_picture(token, size, &separator)
                } else {
                    token.to_owned()
                };
                p.push_str(&modifier);
                slot.insert(p)
            }
        };
        match format_integer(&number, picture, words) {
            Ok(text) => out.push_str(&text),
            Err(_) => out.push_str(&format_integer(&number, "1", WordLang::English)?),
        }
    }
    out.push_str(suffix);
    Ok(string(out))
}

/// The digits of `token` as a picture with `separator` between groups of
/// `size` digits, counted from the right, and one optional digit before
/// the first separator so that a longer number is grouped throughout.
fn grouped_picture(token: &str, size: u64, separator: &str) -> String {
    let digits: Vec<char> = token.chars().collect();
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    let width = digits.len().max(size.saturating_add(1));
    let mut picture = String::new();
    // Places are counted from the right, from 1.
    for place in (1..=width).rev() {
        picture.push(if place <= digits.len() {
            digits[digits.len() - place]
        } else {
            '#'
        });
        if place > 1 && (place - 1) % size == 0 {
            picture.push_str(separator);
        }
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;
    use urdr_xdm::AtomicValue;

    fn run(numbers: &[i64], format: &str, rest: [&str; 4]) -> XdmResult<String> {
        let numbers: Vec<Item> = numbers
            .iter()
            .map(|n| Item::Atomic(AtomicValue::integer(*n)))
            .collect();
        let mut args = vec![Sequence::from(numbers), string(format)];
        args.extend(rest.iter().map(|s| string(*s)));
        let out = format_numbers(&args)?;
        Ok(match out.get(0) {
            Some(Item::Atomic(a)) => a.as_str().unwrap_or_default().to_owned(),
            _ => String::new(),
        })
    }

    fn plain(numbers: &[i64], format: &str) -> String {
        run(numbers, format, ["", "", "", ""]).expect("formats")
    }

    #[test]
    fn tokens_and_punctuation() {
        assert_eq!(plain(&[1, 2, 3, 4, 5], "A.1-i)"), "A.2-iii-iv-v)");
        assert_eq!(plain(&[3], "[1]"), "[3]");
        assert_eq!(plain(&[], "[1]"), "[]");
        assert_eq!(plain(&[1, 2, 3], "1"), "1.2.3");
        assert_eq!(plain(&[7, 8], "001"), "007.008");
    }

    #[test]
    fn a_format_without_a_token_is_written_on_both_sides() {
        assert_eq!(plain(&[1, 2, 3], ""), "1.2.3");
        assert_eq!(plain(&[1, 2, 3], "-"), "-1.2.3-");
    }

    #[test]
    fn a_token_format_integer_rejects_falls_back_to_decimal() {
        assert_eq!(plain(&[5], "zz"), "5");
    }

    #[test]
    fn grouping() {
        let g = |n: i64, format: &str, sep: &str, size: &str| {
            run(&[n], format, ["", "", sep, size]).expect("formats")
        };
        assert_eq!(g(1_234_567, "1", ",", "3"), "1,234,567");
        assert_eq!(g(1_234_567, "(0001)", "..", " 3 "), "(1234567)");
        assert_eq!(g(7, "1", ",", "-2"), "7");
        assert_eq!(g(7, "1", "", "3"), "7");
        assert_eq!(g(1_234_567, "1", ",", "99999999999999999999"), "1234567");
        assert_eq!(
            g(1500, "\u{661}", "'", "2"),
            "\u{661}\u{665}'\u{660}\u{660}"
        );
        assert_eq!(
            run(&[1], "1", ["", "", ",", "x"])
                .expect_err("fails")
                .code(),
            "FORG0001"
        );
    }

    #[test]
    fn ordinals_and_languages() {
        let o = |n: &[i64], format: &str, lang: &str, ordinal: &str| {
            run(n, format, [lang, ordinal, "", ""])
        };
        assert_eq!(o(&[3, 4], "[a]", "", "yes").expect("formats"), "[c.d]");
        assert_eq!(
            o(&[3, 4], "Ww|w", "de", "yes").expect("formats"),
            "Dritte|vierte"
        );
        assert_eq!(o(&[3], "w", "", "no").expect("formats"), "three");
        assert_eq!(o(&[], "1", "!!", "").expect_err("fails").code(), "XTDE0030");
    }
}
