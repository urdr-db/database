//! `fn:unparsed-text`, `fn:unparsed-text-lines`,
//! `fn:unparsed-text-available` and `fn:json-doc`: text resources,
//! answered by [`AvailableDocuments::unparsed_text`](crate::AvailableDocuments::unparsed_text).
//! A relative URI is resolved against the static base URI first.

use urdr_xdm::{AtomicType, AtomicValue, Item};
use urdr_xq_functions::Namespace;
use urdr_xq_plan::Span;

use crate::DynamicError;
use crate::eval::{Cx, R, atomize_all};

/// The functions of the `fn` namespace that [`call`] answers.
pub(crate) const FUNCTIONS: &[&str] = &[
    "unparsed-text",
    "unparsed-text-lines",
    "unparsed-text-available",
    "json-doc",
];

/// Runs one of the text resource functions, or `None` if `local` is not
/// one.
pub(crate) fn call(
    local: &str,
    args: &[Vec<Item>],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<Vec<Item>>> {
    if !FUNCTIONS.contains(&local) {
        return None;
    }
    Some(run(local, args, cx, span))
}

fn run(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let href = string_argument(&args[0], "the URI", span)?;
    let encoding = match (local, args.get(1)) {
        ("json-doc", _) | (_, None) => None,
        // The encoding is an xs:string, not optional.
        (_, Some(e)) => Some(
            string_argument(e, "the encoding", span)?.ok_or_else(|| type_error_encoding(span))?,
        ),
    };
    if local == "unparsed-text-available" {
        let ok = href.is_some_and(|h| text(&h, encoding.as_deref(), cx, span).is_ok());
        return Ok(vec![Item::Atomic(AtomicValue::boolean(ok))]);
    }
    let Some(href) = href else {
        return Ok(Vec::new());
    };
    let text = if local == "json-doc" {
        json_text(&href, cx, span)?
    } else {
        text(&href, encoding.as_deref(), cx, span)?
    };
    match local {
        "unparsed-text" => Ok(vec![Item::Atomic(AtomicValue::string(text))]),
        "unparsed-text-lines" => Ok(lines(&text)
            .map(|l| Item::Atomic(AtomicValue::string(l)))
            .collect()),
        _ => {
            let Some(parse_json) = urdr_xq_functions::lookup(
                Namespace::Fn.uri(),
                "parse-json",
                urdr_xq_syntax::Version::V3_1,
            ) else {
                return Err(DynamicError::w3c("FOJS0001", "parse-json is missing", span));
            };
            let mut call_args = vec![vec![Item::Atomic(AtomicValue::string(text))]];
            call_args.extend(args.get(1).cloned());
            crate::functions::builtin(parse_json, call_args, cx, span)
        }
    }
}

/// The lines of a text: split at `\n`, `\r\n` and `\r`, without a last
/// empty line after a final line break.
pub(crate) fn lines(text: &str) -> impl Iterator<Item = &str> {
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .or_else(|| text.strip_suffix('\r'))
        .unwrap_or(text);
    let empty = text.is_empty();
    text.split('\n')
        .flat_map(|l| {
            let l = l.strip_suffix('\r').unwrap_or(l);
            l.split('\r')
        })
        .filter(move |_| !empty)
}

fn string_argument(arg: &[Item], what: &str, span: Span) -> R<Option<String>> {
    let atoms = atomize_all(Box::new(arg.iter().cloned().map(Ok)), span)?;
    match atoms.as_slice() {
        [] => Ok(None),
        [a] if [
            AtomicType::String,
            AtomicType::UntypedAtomic,
            AtomicType::AnyUri,
        ]
        .iter()
        .any(|t| a.type_annotation().is_subtype_of(*t)) =>
        {
            Ok(a.as_str().map(str::to_owned))
        }
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            format!("{what} must be a single string"),
            span,
        )),
    }
}

fn type_error_encoding(span: Span) -> DynamicError {
    DynamicError::w3c("XPTY0004", "the encoding must be a single string", span)
}

fn cannot_read(href: &str, why: &str, span: Span) -> DynamicError {
    DynamicError::w3c("FOUT1170", format!("cannot read '{href}': {why}"), span)
}

/// Resolves `href` against the static base URI, when there is one.
pub(crate) fn resolve(href: &str, cx: &Cx<'_>) -> Result<String, String> {
    match cx.base_uri() {
        Some(base) => {
            urdr_xq_functions::builtins::resolve_uri(href, base).map_err(|e| e.message().to_owned())
        }
        None => Ok(href.to_owned()),
    }
}

/// The text of the resource `href`, checked for characters XML cannot
/// hold.
fn text(href: &str, encoding: Option<&str>, cx: &Cx<'_>, span: Span) -> R<String> {
    if href.contains('#') {
        return Err(cannot_read(href, "a URI with a fragment", span));
    }
    let uri = resolve(href, cx).map_err(|why| cannot_read(href, &why, span))?;
    let documents =
        cx.q.ctx
            .documents
            .as_deref()
            .ok_or_else(|| cannot_read(href, "this query has no text resources", span))?;
    let text = documents.unparsed_text(&uri, encoding).map_err(|mut e| {
        e.span = span;
        e
    })?;
    if let Some(c) = text.chars().find(|c| !xml_char(*c)) {
        return Err(DynamicError::w3c(
            "FOUT1190",
            format!(
                "'{href}' holds the character U+{:04X}, which XML cannot hold",
                u32::from(c)
            ),
            span,
        ));
    }
    Ok(text)
}

/// The text of a JSON resource for `fn:json-doc`: UTF-8, UTF-16 or
/// UTF-32, told apart by a byte order mark or by the pattern of zero bytes
/// in the first four (RFC 4627, section 3). Bytes that do not decode
/// raise `FOUT1200`. Characters XML cannot hold are left for the JSON
/// parser, which rejects them outside strings (Functions and Operators
/// 3.1, section 17.5.4).
fn json_text(href: &str, cx: &Cx<'_>, span: Span) -> R<String> {
    if href.contains('#') {
        return Err(cannot_read(href, "a URI with a fragment", span));
    }
    let uri = resolve(href, cx).map_err(|why| cannot_read(href, &why, span))?;
    let documents =
        cx.q.ctx
            .documents
            .as_deref()
            .ok_or_else(|| cannot_read(href, "this query has no text resources", span))?;
    let bytes = documents.resource_bytes(&uri).map_err(|mut e| {
        e.span = span;
        e
    })?;
    decode_json(&bytes).ok_or_else(|| {
        DynamicError::w3c(
            "FOUT1200",
            format!("'{href}' is not UTF-8, UTF-16 or UTF-32 text"),
            span,
        )
    })
}

fn decode_json(bytes: &[u8]) -> Option<String> {
    fn wide(bytes: &[u8], size: usize, big: bool) -> Option<String> {
        if bytes.len() % size != 0 {
            return None;
        }
        if size == 2 {
            let units = bytes.chunks(2).map(|c| {
                if big {
                    u16::from_be_bytes([c[0], c[1]])
                } else {
                    u16::from_le_bytes([c[0], c[1]])
                }
            });
            return char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .ok();
        }
        bytes
            .chunks(4)
            .map(|c| {
                let b = [c[0], c[1], c[2], c[3]];
                char::from_u32(if big {
                    u32::from_be_bytes(b)
                } else {
                    u32::from_le_bytes(b)
                })
            })
            .collect()
    }
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()).ok(),
        [0, 0, 0xFE, 0xFF, rest @ ..] => wide(rest, 4, true),
        [0xFF, 0xFE, 0, 0, rest @ ..] => wide(rest, 4, false),
        [0xFE, 0xFF, rest @ ..] => wide(rest, 2, true),
        [0xFF, 0xFE, rest @ ..] => wide(rest, 2, false),
        [0, 0, 0, _, ..] => wide(bytes, 4, true),
        [_, 0, 0, 0, ..] => wide(bytes, 4, false),
        [0, _, 0, _, ..] => wide(bytes, 2, true),
        [_, 0, _, 0, ..] => wide(bytes, 2, false),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

#[cfg(test)]
mod tests {
    use super::lines;

    #[test]
    fn json_encodings() {
        use super::decode_json;
        let d = |b: &[u8]| decode_json(b);
        assert_eq!(d(b"[1]").as_deref(), Some("[1]"));
        assert_eq!(d(b"\0[\x001\0]").as_deref(), Some("[1]"));
        assert_eq!(d(b"[\x001\0]\0").as_deref(), Some("[1]"));
        assert_eq!(d(b"\xFF\xFE[\0]\0").as_deref(), Some("[]"));
        assert_eq!(d(b"[\0]").as_deref(), Some("[\0]"));
        assert_eq!(d(b"[\"\xE9\"]"), None);
    }

    #[test]
    fn line_breaks() {
        fn l(s: &str) -> Vec<&str> {
            lines(s).collect()
        }
        assert_eq!(l("a\nb\r\nc\rd"), ["a", "b", "c", "d"]);
        assert_eq!(l("a\n"), ["a"]);
        assert_eq!(l("a\n\n"), ["a", ""]);
        assert!(l("").is_empty());
    }
}
