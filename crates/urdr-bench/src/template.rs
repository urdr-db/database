//! Splits a fixture into markup and text, and writes text back with
//! made-up words. The generators use a fixture as a template: markup is
//! copied as it is, text is replaced.

use crate::rng::Rng;
use crate::words::{Lang, Words, reword};

/// One piece of a fixture, as a slice of its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Piece<'a> {
    Start {
        name: &'a str,
        raw: &'a str,
    },
    Empty {
        name: &'a str,
        raw: &'a str,
    },
    End {
        name: &'a str,
        raw: &'a str,
    },
    Text(&'a str),
    /// A comment, processing instruction or XML declaration.
    Other(&'a str),
}

impl<'a> Piece<'a> {
    pub(crate) fn raw(self) -> &'a str {
        match self {
            Self::Start { raw, .. }
            | Self::Empty { raw, .. }
            | Self::End { raw, .. }
            | Self::Text(raw)
            | Self::Other(raw) => raw,
        }
    }

    pub(crate) fn is_start(self, n: &str) -> bool {
        matches!(self, Self::Start { name, .. } if name == n)
    }

    pub(crate) fn is_end(self, n: &str) -> bool {
        matches!(self, Self::End { name, .. } if name == n)
    }
}

/// Splits `src` into pieces. Enough for the fixtures, which have no
/// CDATA sections, DOCTYPE or `>` inside attribute values.
pub(crate) fn tokenize(src: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            out.push(Piece::Text(&rest[..end]));
            rest = &rest[end..];
            continue;
        }
        let (close, other) = if rest.starts_with("<!--") {
            ("-->", true)
        } else if rest.starts_with("<?") {
            ("?>", true)
        } else {
            (">", false)
        };
        let end = rest.find(close).map_or(rest.len(), |i| i + close.len());
        let raw = &rest[..end];
        rest = &rest[end..];
        if other {
            out.push(Piece::Other(raw));
            continue;
        }
        let body = raw.trim_start_matches(['<', '/']);
        let name_end = body
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .unwrap_or(body.len());
        let name = &body[..name_end];
        out.push(if raw.starts_with("</") {
            Piece::End { name, raw }
        } else if raw.ends_with("/>") {
            Piece::Empty { name, raw }
        } else {
            Piece::Start { name, raw }
        });
    }
    out
}

/// The value of attribute `name` in the start tag `raw`.
pub(crate) fn attr<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
    let pat = format!("{name}=\"");
    let mut from = 0;
    while let Some(i) = raw[from..].find(&pat) {
        let at = from + i;
        if raw[..at].ends_with(char::is_whitespace) {
            let v = &raw[at + pat.len()..];
            return v.find('"').map(|e| &v[..e]);
        }
        from = at + pat.len();
    }
    None
}

/// `raw` with attribute `name` set to `value` (which must need no escaping).
/// The attribute must already be present; otherwise `raw` is returned.
pub(crate) fn set_attr(raw: &str, name: &str, value: &str, out: &mut String) {
    if let Some(old) = attr(raw, name) {
        // `attr` returns a subslice of `raw`, so the offset is exact.
        let start = old.as_ptr() as usize - raw.as_ptr() as usize;
        out.push_str(&raw[..start]);
        out.push_str(value);
        out.push_str(&raw[start + old.len()..]);
    } else {
        out.push_str(raw);
    }
}

/// The index of the piece that closes the element opened at `start`.
pub(crate) fn matching_end(pieces: &[Piece<'_>], start: usize) -> usize {
    let mut depth = 0usize;
    for (i, p) in pieces.iter().enumerate().skip(start) {
        match p {
            Piece::Start { .. } => depth += 1,
            Piece::End { .. } => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    pieces.len() - 1
}

/// A part of a template, ready to be written out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seg {
    /// Copied unchanged.
    Raw(&'static str),
    /// Text whose words are replaced with made-up words in a language.
    Text(&'static str, Lang),
}

/// Made-up word lists for every language.
#[derive(Debug)]
pub(crate) struct Vocab {
    czech: Words,
    latin: Words,
    english: Words,
}

impl Vocab {
    pub(crate) fn new() -> Self {
        Self {
            czech: Words::new(Lang::Czech),
            latin: Words::new(Lang::Latin),
            english: Words::new(Lang::English),
        }
    }

    pub(crate) fn words(&self, lang: Lang) -> &Words {
        match lang {
            Lang::Czech => &self.czech,
            Lang::Latin => &self.latin,
            Lang::English => &self.english,
        }
    }

    pub(crate) fn write(&self, seg: Seg, rng: &mut Rng, out: &mut String) {
        match seg {
            Seg::Raw(s) => out.push_str(s),
            Seg::Text(t, lang) => reword(t, self.words(lang), rng, out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenize_round_trips_fixtures() {
        for src in [crate::fixtures::HALLER, crate::fixtures::SERMO] {
            let joined: String = tokenize(src).iter().map(|p| p.raw()).collect();
            assert_eq!(joined, src);
        }
    }

    #[test]
    fn attributes() {
        let raw = "<subEntry num=\"1\" search=\"vesmir\" page=\"1\">";
        assert_eq!(attr(raw, "search"), Some("vesmir"));
        assert_eq!(attr(raw, "um"), None);
        let mut out = String::new();
        set_attr(raw, "num", "12", &mut out);
        assert_eq!(out, "<subEntry num=\"12\" search=\"vesmir\" page=\"1\">");
    }
}
