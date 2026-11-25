//! What every host that runs a stylesheet for someone does the same way:
//! the server's `Transform` request (`urdr-engine`) and Urðr Studio's
//! offline run (`urdr-validate-wasm`, decision `offline-transform`). Kept
//! here once, so a stylesheet starts, reports its messages, names its
//! outputs and fails the same way in both.

use urdr_xdm::Sequence;
use urdr_xml_serialize::{Method, Params};

use crate::error::XsltError;
use crate::generate::{Entry, QName};
use crate::transform::{Messages, Note};

/// The start of a message that is a warning of the stylesheet's modes
/// (`warning-on-no-match`, `warning-on-multiple-match`).
pub const WARNING_PREFIX: &str = "warning: ";

/// Reads `local` or `Q{uri}local`, as a request names a template, mode
/// or parameter.
///
/// # Errors
/// Why `text` is not such a name.
pub fn eqname(text: &str) -> Result<QName, String> {
    let bad = || format!("{text:?} is not a name such as 'main' or 'Q{{urn:example}}main'");
    let (uri, local) = match text.strip_prefix("Q{") {
        Some(rest) => rest.split_once('}').ok_or_else(bad)?,
        None => ("", text),
    };
    let ok = !local.is_empty()
        && !local.contains(':')
        && local
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !local.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.');
    if ok {
        Ok((uri.to_owned(), local.to_owned()))
    } else {
        Err(bad())
    }
}

/// Where a run starts: the named template, or the mode, a request names;
/// `None` for the stylesheet's own default.
///
/// # Errors
/// Both are named, or one is not a name.
pub fn entry(
    initial_template: Option<&str>,
    initial_mode: Option<&str>,
) -> Result<Option<Entry>, String> {
    match (initial_template, initial_mode) {
        (Some(_), Some(_)) => Err("give an initial template or an initial mode, not both".into()),
        (Some(t), None) => Ok(Some(Entry::Template(eqname(t)?))),
        (None, Some(m)) => Ok(Some(Entry::Mode(Some(eqname(m)?)))),
        (None, None) => Ok(None),
    }
}

/// The code to report for `e`, and its message: a code the evaluator
/// raised under another name keeps that name in the message, and the
/// place in the stylesheet ends it.
#[must_use]
pub fn error_report(e: &XsltError) -> (&'static str, String) {
    let code = urdr_xq_exec::static_code(e.code());
    let mut message = e.message().to_owned();
    if code != e.code() {
        message = format!("{}: {message}", e.code());
    }
    if let Some(l) = e.location() {
        message = format!("{message} (at {l})");
    }
    (code, message)
}

/// The texts of the messages in `sink`, in the order made: an
/// `xsl:message` or failed `xsl:assert` serialized as XML without a
/// declaration (or adaptively, when not XML), a warning after
/// [`WARNING_PREFIX`].
#[must_use]
pub fn message_texts(sink: &Messages) -> Vec<String> {
    sink.take_all()
        .into_iter()
        .map(|note| match note {
            Note::Message(m) => message_text(&m),
            Note::Warning(w) => format!("{WARNING_PREFIX}{w}"),
        })
        .collect()
}

fn message_text(message: &Sequence) -> String {
    let xml = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    let adaptive = Params {
        method: Method::Adaptive,
        ..xml.clone()
    };
    urdr_xml_serialize::serialize_to_bytes(message, &xml)
        .or_else(|_| urdr_xml_serialize::serialize_to_bytes(message, &adaptive))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

/// A serialized result's output method, by name, and its media type: the
/// output definition's `media-type`, or the method's usual one.
#[must_use]
pub fn output_kind(params: &Params) -> (&'static str, String) {
    let (method, usual) = match params.method {
        Method::Xml => ("xml", "application/xml"),
        Method::Html => ("html", "text/html"),
        Method::Xhtml => ("xhtml", "application/xhtml+xml"),
        Method::Text => ("text", "text/plain"),
        Method::Json => ("json", "application/json"),
        Method::Adaptive => ("adaptive", "text/plain"),
    };
    (
        method,
        params
            .media_type
            .clone()
            .unwrap_or_else(|| usual.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn reads_names() {
        assert_eq!(eqname("main").unwrap(), (String::new(), "main".into()));
        assert_eq!(
            eqname("Q{urn:x}main").unwrap(),
            ("urn:x".into(), "main".into())
        );
        assert!(eqname("p:main").is_err());
        assert!(eqname("").is_err());
        assert!(eqname("Q{urn:x").is_err());
    }

    #[test]
    fn reads_entries() {
        assert!(entry(Some("a"), Some("b")).is_err());
        assert_eq!(entry(None, None).unwrap(), None);
        assert_eq!(
            entry(Some("main"), None).unwrap(),
            Some(Entry::Template((String::new(), "main".into())))
        );
    }
}
