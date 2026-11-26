//! URI functions (Functions and Operators 3.1, sections 6.1 and 7.x):
//! `resolve-uri`, `encode-for-uri`, `iri-to-uri` and `escape-html-uri`.

use urdr_xdm::{AtomicValue, Sequence, XdmError, XdmResult};
use urdr_xml_parse::uri::{has_scheme, resolve_reference};

fn invalid(what: &str, uri: &str) -> XdmError {
    XdmError::new("FORG0002", format!("{what} '{uri}' is not a valid URI"))
}

/// Whether `uri` is acceptable as an `xs:anyURI` reference here.
fn plausible(uri: &str) -> bool {
    !uri.contains(' ') && plausible_with_spaces(uri)
}

/// [`plausible`], with spaces allowed: `fn:resolve-uri` takes them, as a
/// legacy extended IRI may hold them (Functions and Operators 3.1,
/// section 6.1 lets a processor accept those), and leaves them as they
/// are.
fn plausible_with_spaces(uri: &str) -> bool {
    !uri.chars()
        .any(|c| matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`'))
        && uri.matches('#').count() <= 1
        && percent_escapes_valid(uri)
        && (has_scheme(uri) || !first_segment_has_colon(uri))
}

/// Whether `uri` is a valid URI reference, absolute or relative, as
/// [`resolve_uri`] accepts them.
#[must_use]
pub fn valid_reference(uri: &str) -> bool {
    plausible(uri)
}

/// Whether every `%` starts an escape of two hexadecimal digits.
fn percent_escapes_valid(uri: &str) -> bool {
    let b = uri.as_bytes();
    b.iter().enumerate().all(|(i, &c)| {
        c != b'%'
            || (b.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit))
    })
}

/// A relative reference whose first path segment holds a `:` would read
/// as a scheme (RFC 3986, section 4.2), so it is not a valid reference.
fn first_segment_has_colon(uri: &str) -> bool {
    uri.split(['/', '?', '#'])
        .next()
        .is_some_and(|s| s.contains(':'))
}

/// Resolves `relative` against the absolute URI `base` (RFC 3986,
/// section 5.2).
///
/// # Errors
/// `FORG0002` if either is not a valid URI, or `base` is relative or has
/// a fragment.
pub fn resolve_uri(relative: &str, base: &str) -> XdmResult<String> {
    resolve(relative, base, plausible)
}

fn resolve(relative: &str, base: &str, plausible: fn(&str) -> bool) -> XdmResult<String> {
    if !plausible(relative) {
        return Err(invalid("the relative reference", relative));
    }
    if !plausible(base) {
        return Err(invalid("the base", base));
    }
    resolve_reference(relative, base).ok_or_else(|| {
        // A relative base is not a suitable base (Functions and Operators
        // 3.1, section 5.1.1), like one with a fragment.
        if has_scheme(base) {
            XdmError::new("FORG0002", format!("the base URI '{base}' has a fragment"))
        } else {
            XdmError::new("FORG0002", format!("the base URI '{base}' is not absolute"))
        }
    })
}

/// Percent-encodes every byte of `s` for which `keep` is false.
fn percent_encode(s: &str, keep: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if keep(c) {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

fn unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~')
}

fn string_result(s: String) -> XdmResult<Sequence> {
    Ok(Sequence::one(AtomicValue::string(s)))
}

/// The URI functions, or `None` if `local` is not one.
pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    Some(match local {
        "resolve-uri" if args.len() == 2 => (|| {
            let Some(relative) = super::opt_string(&args[0])? else {
                return Ok(Sequence::empty());
            };
            // An empty base comes from `resolve-uri($r)` without a static
            // base URI.
            let Some(base) = super::opt_string(&args[1])? else {
                if has_scheme(&relative) && plausible_with_spaces(&relative) {
                    return Ok(Sequence::one(AtomicValue::any_uri(relative)));
                }
                return Err(XdmError::new(
                    "FONS0005",
                    "there is no static base URI to resolve against",
                ));
            };
            Ok(Sequence::one(AtomicValue::any_uri(resolve(
                &relative,
                &base,
                plausible_with_spaces,
            )?)))
        })(),
        "encode-for-uri" => (|| {
            let s = super::opt_string(&args[0])?.unwrap_or_default();
            string_result(percent_encode(&s, unreserved))
        })(),
        "iri-to-uri" => (|| {
            let s = super::opt_string(&args[0])?.unwrap_or_default();
            string_result(percent_encode(&s, |c| {
                c.is_ascii()
                    && !c.is_ascii_control()
                    && !matches!(
                        c,
                        ' ' | '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`'
                    )
            }))
        })(),
        "escape-html-uri" => (|| {
            let s = super::opt_string(&args[0])?.unwrap_or_default();
            string_result(percent_encode(&s, |c| (' '..='~').contains(&c)))
        })(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn rfc_3986_examples() {
        let base = "http://a/b/c/d;p?q";
        for (r, expected) in [
            ("g:h", "g:h"),
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("#s", "http://a/b/c/d;p?q#s"),
            ("g#s", "http://a/b/c/g#s"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("./", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../g", "http://a/g"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("g.", "http://a/b/c/g."),
            ("g/../h", "http://a/b/c/h"),
            ("g;x=1/../y", "http://a/b/c/y"),
        ] {
            assert_eq!(resolve_uri(r, base).unwrap(), expected, "{r}");
        }
        assert_eq!(resolve_uri("x", "rel").unwrap_err().code(), "FORG0002");
        assert_eq!(
            resolve_uri(":", "http://a/").unwrap_err().code(),
            "FORG0002"
        );
        assert_eq!(
            resolve_uri("%gg", "http://a/").unwrap_err().code(),
            "FORG0002"
        );
        assert_eq!(resolve_uri("a%20b", "http://a/").unwrap(), "http://a/a%20b");
    }

    #[test]
    fn encoding() {
        assert_eq!(percent_encode("a b/é", unreserved), "a%20b%2F%C3%A9");
    }
}
