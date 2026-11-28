//! The character stage of serialization: character maps, Unicode
//! normalization, escaping, and characters the encoding cannot hold.

use std::collections::BTreeMap;

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use urdr_xdm::{XdmError, XdmResult};

use crate::params::{NormalizationForm, Params};

/// The repertoire of the output encoding.
#[derive(Debug, Clone, Copy)]
enum Repertoire {
    /// UTF-8 or UTF-16: every character.
    Unicode,
    /// US-ASCII.
    Ascii,
    /// ISO-8859-1.
    Latin1,
    /// Another encoding that `encoding_rs` can write.
    Other(&'static encoding_rs::Encoding),
}

fn repertoire(name: &str) -> Option<Repertoire> {
    let lower = name.to_ascii_lowercase();
    Some(match lower.as_str() {
        "utf-8" | "utf8" | "utf-16" | "utf-16be" | "utf-16le" => Repertoire::Unicode,
        "us-ascii" | "ascii" | "iso646-us" => Repertoire::Ascii,
        "iso-8859-1" | "latin1" | "l1" | "iso_8859-1" => Repertoire::Latin1,
        _ => {
            let enc = encoding_rs::Encoding::for_label(lower.as_bytes())?;
            // encoding_rs writes UTF-16 and replacement encodings as
            // UTF-8; only real output encodings are accepted here.
            if enc.output_encoding() != enc {
                return None;
            }
            Repertoire::Other(enc)
        }
    })
}

/// Checks that the `encoding` parameter names an encoding Urdr can write.
///
/// # Errors
/// `SESU0007` otherwise.
pub(crate) fn check_encoding(name: &str) -> XdmResult<()> {
    repertoire(name)
        .map(|_| ())
        .ok_or_else(|| unsupported(name))
}

fn unsupported(name: &str) -> XdmError {
    XdmError::new(
        "SESU0007",
        format!("the output encoding {name} is not supported"),
    )
}

/// Encodes serialized text in the `encoding` parameter's encoding, with a
/// byte order mark when asked for.
///
/// # Errors
/// `SESU0007` for an encoding Urdr cannot write.
pub(crate) fn encode(text: &str, params: &Params) -> XdmResult<Vec<u8>> {
    let lower = params.encoding.to_ascii_lowercase();
    let mut out = Vec::with_capacity(text.len() + 3);
    match lower.as_str() {
        "utf-16" | "utf-16be" | "utf-16le" => {
            let le = lower == "utf-16le";
            if params.byte_order_mark || lower == "utf-16" {
                out.extend_from_slice(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
            }
            for unit in text.encode_utf16() {
                out.extend_from_slice(&if le {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
        }
        _ => {
            let rep = repertoire(&lower).ok_or_else(|| unsupported(&params.encoding))?;
            match rep {
                Repertoire::Unicode => {
                    if params.byte_order_mark {
                        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
                    }
                    out.extend_from_slice(text.as_bytes());
                }
                // The writer already replaced every character the
                // encoding lacks.
                Repertoire::Ascii | Repertoire::Latin1 => {
                    out.extend(
                        text.chars()
                            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')),
                    );
                }
                Repertoire::Other(enc) => {
                    let (bytes, _, _) = enc.encode(text);
                    out.extend_from_slice(&bytes);
                }
            }
        }
    }
    Ok(out)
}

/// How text is escaped in one place of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Escape {
    /// XML character data.
    XmlText,
    /// An XML attribute value in double quotes.
    XmlAttribute,
    /// HTML character data.
    HtmlText,
    /// An HTML attribute value in double quotes.
    HtmlAttribute,
    /// No escaping (the text method, `script` and `style` in HTML):
    /// characters the encoding lacks are an error.
    None,
}

/// Where serialized text goes, with the character stage applied.
pub(crate) struct Out<'p> {
    /// The text written so far.
    pub(crate) buf: String,
    repertoire: Repertoire,
    maps: &'p BTreeMap<char, String>,
    form: NormalizationForm,
    /// Markup is XML 1.0, which has no way to write the C0 controls.
    xml10: bool,
    /// A character the encoding lacks is written as a character
    /// reference also where the syntax has none, instead of `SERE0008`
    /// (the adaptive method; see [`Out::recovering`]).
    recover: bool,
}

impl<'p> Out<'p> {
    pub(crate) fn new(params: &'p Params) -> XdmResult<Self> {
        Ok(Self {
            buf: String::new(),
            repertoire: repertoire(&params.encoding)
                .ok_or_else(|| unsupported(&params.encoding))?,
            maps: &params.character_maps,
            form: params.normalization_form,
            xml10: params.version.as_deref() != Some("1.1"),
            recover: false,
        })
    }

    /// The same writer for the adaptive method, which may recover from
    /// serialization errors (Serialization 3.1, section 10: the behavior
    /// is implementation-defined). A character the encoding lacks is
    /// written as a hexadecimal character reference wherever it stands:
    /// in a comment, a name or an atomic value too. The reference is the
    /// error indicator; the output is for a person to read, not to parse.
    pub(crate) fn recovering(mut self) -> Self {
        self.recover = true;
        self
    }

    /// Writes `c`, which the encoding lacks, where no reference is
    /// allowed.
    ///
    /// # Errors
    /// `SERE0008`, unless this writer recovers.
    fn lacking(&mut self, c: char) -> XdmResult<()> {
        if !self.recover {
            return Err(not_encodable(c));
        }
        self.buf.push_str(&format!("&#x{:X};", u32::from(c)));
        Ok(())
    }

    /// Whether the output encoding holds `c`.
    pub(crate) fn encodable(&self, c: char) -> bool {
        let n = u32::from(c);
        match self.repertoire {
            Repertoire::Unicode => true,
            Repertoire::Ascii => n < 0x80,
            Repertoire::Latin1 => n < 0x100,
            Repertoire::Other(enc) => {
                n < 0x80 || {
                    let mut b = [0u8; 4];
                    !enc.encode(c.encode_utf8(&mut b)).2
                }
            }
        }
    }

    /// Writes markup as is: names, delimiters, comment and processing
    /// instruction text.
    ///
    /// # Errors
    /// `SERE0008` when the encoding lacks one of its characters.
    pub(crate) fn raw(&mut self, s: &str) -> XdmResult<()> {
        // Every encoding holds ASCII.
        if matches!(self.repertoire, Repertoire::Unicode)
            || s.is_ascii()
            || s.chars().all(|c| self.encodable(c))
        {
            self.buf.push_str(s);
            return Ok(());
        }
        for c in s.chars() {
            if self.encodable(c) {
                self.buf.push(c);
            } else {
                self.lacking(c)?;
            }
        }
        Ok(())
    }

    /// Writes ASCII markup that needs no check.
    #[inline(always)]
    pub(crate) fn push(&mut self, s: &str) {
        self.buf.push_str(s);
    }

    /// Writes text content: character maps first, then normalization of
    /// the unmapped runs, then escaping (Serialization 3.1, section 4).
    pub(crate) fn text(&mut self, s: &str, escape: Escape) -> XdmResult<()> {
        if self.form == NormalizationForm::FullyNormalized {
            self.check_fully_normalized(s)?;
        }
        if self.maps.is_empty() {
            return self.unmapped(s, escape);
        }
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if let Some(m) = self.maps.get(&c) {
                self.unmapped(&s[start..i], escape)?;
                self.buf.push_str(m);
                start = i + c.len_utf8();
            }
        }
        self.unmapped(&s[start..], escape)
    }

    /// Applies normalization only.
    pub(crate) fn normalize<'a>(&self, s: &'a str) -> std::borrow::Cow<'a, str> {
        match self.form {
            NormalizationForm::None => s.into(),
            NormalizationForm::Nfc | NormalizationForm::FullyNormalized => {
                ComposingNormalizerBorrowed::new_nfc().normalize(s)
            }
            NormalizationForm::Nfkc => ComposingNormalizerBorrowed::new_nfkc().normalize(s),
            NormalizationForm::Nfd => DecomposingNormalizerBorrowed::new_nfd().normalize(s),
            NormalizationForm::Nfkd => DecomposingNormalizerBorrowed::new_nfkd().normalize(s),
        }
    }

    /// With `normalization-form="fully-normalized"`, a text node or
    /// attribute value may not begin with a combining character
    /// (Serialization 3.1, section 2, and Character Model 1.0).
    ///
    /// # Errors
    /// `SERE0012` when `s` begins with one.
    fn check_fully_normalized(&self, s: &str) -> XdmResult<()> {
        if self.form == NormalizationForm::FullyNormalized
            && let Some(c) = s.chars().next()
            && icu_normalizer::properties::CanonicalCombiningClassMapBorrowed::new()
                .get32_u8(u32::from(c))
                != 0
        {
            return Err(XdmError::new(
                "SERE0012",
                format!(
                    "fully-normalized output cannot have text that begins with the combining character U+{:04X}",
                    u32::from(c)
                ),
            ));
        }
        Ok(())
    }

    /// Writes text without character maps: an attribute value that
    /// `escape-uri-attributes` has escaped (Serialization 3.1, section 11).
    ///
    /// # Errors
    /// `SERE0008` when the encoding lacks one of its characters.
    pub(crate) fn text_unmapped(&mut self, s: &str, escape: Escape) -> XdmResult<()> {
        self.check_fully_normalized(s)?;
        self.unmapped(s, escape)
    }

    /// The character map's string for `c`, if any.
    pub(crate) fn mapped(&self, c: char) -> Option<&'p String> {
        self.maps.get(&c)
    }

    fn unmapped(&mut self, s: &str, escape: Escape) -> XdmResult<()> {
        if s.is_empty() {
            return Ok(());
        }
        let normalized = if self.form == NormalizationForm::None {
            std::borrow::Cow::Borrowed(s)
        } else {
            self.normalize(s)
        };
        let s: &str = &normalized;
        let bytes = s.as_bytes();
        let markup = matches!(escape, Escape::XmlText | Escape::XmlAttribute);
        // Most text is characters that are written as they are here: a
        // run of them is written at once.
        let unicode = matches!(self.repertoire, Repertoire::Unicode);
        let content = matches!(escape, Escape::XmlText | Escape::HtmlText | Escape::None);
        let table = &PLAIN[usize::from(content) * 2 + usize::from(unicode)];
        let plain = |b: u8| table[usize::from(b)];
        // Most text has no other character at all: the first one is
        // looked for four bytes at a time, then within the four.
        let (fours, _) = bytes.as_chunks::<4>();
        let whole = fours
            .iter()
            .position(|[a, b, c, d]| !(plain(*a) & plain(*b) & plain(*c) & plain(*d)))
            .map_or(fours.len() * 4, |i| i * 4);
        let first = bytes
            .get(whole..)
            .and_then(|tail| tail.iter().position(|b| !plain(*b)));
        let Some(mut at) = first.map(|i| whole + i) else {
            self.buf.push_str(s);
            return Ok(());
        };
        self.buf.push_str(s.get(..at).unwrap_or_default());
        while let Some(rest) = s.get(at..).filter(|rest| !rest.is_empty()) {
            // A run ends before a character: the byte that ends it is
            // ASCII or the first byte of a character.
            let run = bytes
                .get(at..)
                .unwrap_or_default()
                .iter()
                .position(|b| !plain(*b))
                .unwrap_or(rest.len());
            if run > 0 {
                self.buf.push_str(rest.get(..run).unwrap_or_default());
                at += run;
                continue;
            }
            let Some(c) = rest.chars().next() else {
                break;
            };
            at += c.len_utf8();
            let n = u32::from(c);
            let reference = match (escape, c) {
                (Escape::None, _) => {
                    if self.encodable(c) {
                        self.buf.push(c);
                    } else {
                        self.lacking(c)?;
                    }
                    continue;
                }
                (_, '&')
                    if escape == Escape::HtmlAttribute && bytes.get(at).copied() == Some(b'{') =>
                {
                    self.buf.push('&');
                    continue;
                }
                (_, '&') => Some("&amp;"),
                (Escape::HtmlAttribute, '<') => None,
                (_, '<') => Some("&lt;"),
                (Escape::XmlText | Escape::HtmlText | Escape::XmlAttribute, '>') => Some("&gt;"),
                (Escape::XmlAttribute | Escape::HtmlAttribute, '"') => Some("&#34;"),
                (Escape::XmlAttribute, '\t') => Some("&#x9;"),
                (Escape::XmlAttribute | Escape::HtmlAttribute, '\n') => Some("&#xA;"),
                (_, '\r') => Some("&#xD;"),
                _ => None,
            };
            if let Some(r) = reference {
                self.buf.push_str(r);
            } else if markup && self.xml10 && n < 0x20 && c != '\t' && c != '\n' {
                // XML 1.0 has no character reference for these either.
                return Err(XdmError::new(
                    "SERE0006",
                    format!("the character U+{n:04X} cannot be written in XML 1.0"),
                ));
            } else if !self.encodable(c)
                || (markup
                    && (n < 0x20 && c != '\t' && c != '\n'
                        || (0x7F..=0x9F).contains(&n)
                        || n == 0x2028))
                // HTML5 allows the C1 controls only as character
                // references (Serialization 3.1, section 7.4).
                || (matches!(escape, Escape::HtmlText | Escape::HtmlAttribute)
                    && (0x7F..=0x9F).contains(&n))
            {
                self.buf.push_str(&format!("&#x{n:X};"));
            } else {
                self.buf.push(c);
            }
        }
        Ok(())
    }
}

/// Whether a byte of text belongs to a character that is written as it
/// is, so that a run of such bytes can be written at once:
///
/// - printable ASCII other than `&`, `<`, `>` and `"`, which some places
///   escape; every encoding holds it;
/// - a tab or a line feed in `content` (not in an attribute value, where
///   they are written as references);
/// - in an encoding that holds every character (`unicode`), any byte of
///   a character from U+00C0 on that is outside U+2000 to U+2FFF: those
///   are the bytes from 0x80 on other than the first bytes 0xC2 (of the
///   C1 controls, which markup writes as references) and 0xE2 (of
///   U+2028, likewise).
const fn is_plain(b: u8, content: bool, unicode: bool) -> bool {
    match b {
        b'&' | b'<' | b'>' | b'"' => false,
        0x20..=0x7E => true,
        b'\t' | b'\n' => content,
        0xC2 | 0xE2 => false,
        0x80.. => unicode,
        _ => false,
    }
}

/// [`is_plain`] for every byte: by `content` (times two) plus `unicode`.
static PLAIN: [[bool; 256]; 4] = {
    let mut tables = [[false; 256]; 4];
    let mut t = 0;
    while t < 4 {
        let mut b = 0;
        while b < 256 {
            #[allow(clippy::cast_possible_truncation)]
            {
                tables[t][b] = is_plain(b as u8, t >= 2, t % 2 == 1);
            }
            b += 1;
        }
        t += 1;
    }
    tables
};

fn not_encodable(c: char) -> XdmError {
    XdmError::new(
        "SERE0008",
        format!(
            "the character U+{:04X} cannot be written in the output encoding here",
            u32::from(c)
        ),
    )
}
