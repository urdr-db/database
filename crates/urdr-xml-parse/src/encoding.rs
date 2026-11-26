//! Detecting the character encoding of an entity and decoding it to UTF-8
//! (XML 1.0 section 4.3.3 and appendix F).

use std::io::{self, BufRead, Cursor, Read};

use crate::error::{Result, XmlError, encoding};

/// How the encoding was recognized, before the encoding declaration is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Detected {
    /// UTF-8 byte order mark.
    Utf8Bom,
    /// UTF-16 byte order mark, or `<?` in UTF-16.
    Utf16,
    /// Bytes compatible with ASCII; the declaration (if any) decides.
    AsciiCompatible,
}

/// A decoded entity: UTF-8 bytes and what the detection saw.
pub(crate) struct Opened<'a> {
    pub(crate) reader: Box<dyn BufRead + 'a>,
    pub(crate) detected: Detected,
    /// The encoding the bytes are decoded from, as a canonical name.
    pub(crate) encoding: &'static str,
}

/// Bytes read ahead to find the BOM and the encoding declaration.
const PREFIX: usize = 1024;

/// Opens an entity: reads the start to detect the encoding, then returns a
/// reader that yields UTF-8.
pub(crate) fn open<'a>(mut input: Box<dyn Read + 'a>) -> Result<Opened<'a>> {
    let mut prefix = Vec::with_capacity(PREFIX);
    (&mut input)
        .take(PREFIX as u64)
        .read_to_end(&mut prefix)
        .map_err(|e| XmlError::new(crate::ErrorKind::Io, e.to_string()))?;
    let (detected, skip, family) = detect(&prefix)?;
    let rest = Cursor::new(prefix).chain(input);
    let mut rest: Box<dyn Read + 'a> = Box::new(rest);
    if skip > 0 {
        let mut bom = [0; 3];
        rest.read_exact(&mut bom[..skip])
            .map_err(|e| XmlError::new(crate::ErrorKind::Io, e.to_string()))?;
    }
    let name = family.name();
    let reader: Box<dyn BufRead + 'a> = match family {
        Family::Utf8 => Box::new(io::BufReader::with_capacity(64 << 10, rest)),
        other => Box::new(Decoding::new(rest, other)),
    };
    Ok(Opened {
        reader,
        detected,
        encoding: name,
    })
}

/// What the first bytes of an entity say about its encoding: how it was
/// recognized, the length of the byte order mark to skip, and the encoding
/// to decode from.
fn detect(prefix: &[u8]) -> Result<(Detected, usize, Family)> {
    Ok(match prefix {
        [0xEF, 0xBB, 0xBF, ..] => (Detected::Utf8Bom, 3, Family::Utf8),
        [0xFE, 0xFF, ..] => (Detected::Utf16, 2, Family::Rs(encoding_rs::UTF_16BE)),
        [0xFF, 0xFE, ..] => (Detected::Utf16, 2, Family::Rs(encoding_rs::UTF_16LE)),
        [0x00, 0x3C, 0x00, 0x3F, ..] => (Detected::Utf16, 0, Family::Rs(encoding_rs::UTF_16BE)),
        [0x3C, 0x00, 0x3F, 0x00, ..] => (Detected::Utf16, 0, Family::Rs(encoding_rs::UTF_16LE)),
        [0x00, 0x00, ..] | [_, 0x00, 0x00, ..] => {
            return Err(encoding("UCS-4 input is not supported"));
        }
        [0x4C, 0x6F, 0xA7, 0x94, ..] => return Err(encoding("EBCDIC input is not supported")),
        _ => {
            let family = match declared_encoding(prefix) {
                Some(label) => family_for(&label)?,
                None => Family::Utf8,
            };
            (Detected::AsciiCompatible, 0, family)
        }
    })
}

/// For an entity held in memory: when it is UTF-8, how it was recognized
/// and the length of its byte order mark, so the parser can read the bytes
/// where they are; `None` when the bytes have to be decoded first.
pub(crate) fn utf8_in_place(bytes: &[u8]) -> Result<Option<(Detected, usize)>> {
    let prefix = bytes.get(..PREFIX).unwrap_or(bytes);
    let (detected, skip, family) = detect(prefix)?;
    Ok(matches!(family, Family::Utf8).then_some((detected, skip)))
}

/// Whether `declared` (from the encoding declaration) agrees with how the
/// entity was actually decoded.
pub(crate) fn check_declared(declared: &str, opened: Detected, used: &str) -> Result<()> {
    let family = family_for(declared)?;
    let ok = match opened {
        Detected::Utf16 => {
            matches!(family, Family::Rs(e) if e == encoding_rs::UTF_16LE || e == encoding_rs::UTF_16BE)
        }
        Detected::Utf8Bom => matches!(family, Family::Utf8),
        Detected::AsciiCompatible => {
            if matches!(family, Family::Rs(e) if e == encoding_rs::UTF_16LE || e == encoding_rs::UTF_16BE)
            {
                return Err(encoding(
                    "an entity in UTF-16 must begin with a byte order mark",
                ));
            }
            family.name() == used
        }
    };
    if ok {
        Ok(())
    } else {
        Err(encoding(format!(
            "the entity declares encoding '{declared}' but is encoded in {used}"
        )))
    }
}

/// The `encoding` pseudo-attribute of an XML or text declaration at the
/// very start of ASCII-compatible bytes, as written; `None` when the
/// bytes do not start with a declaration or it names no encoding. A
/// reader of text that may be XML, such as `fn:unparsed-text`, takes the
/// encoding from it when nothing else names one.
#[must_use]
pub fn declared_encoding(bytes: &[u8]) -> Option<String> {
    let rest = bytes.strip_prefix(b"<?xml")?;
    if !rest
        .first()
        .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    {
        return None;
    }
    let end = rest.windows(2).position(|w| w == b"?>")?;
    let decl = std::str::from_utf8(&rest[..end]).ok()?;
    let at = decl.find("encoding")?;
    let after = decl[at + "encoding".len()..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let quote = after.chars().next().filter(|q| *q == '"' || *q == '\'')?;
    let value = &after[1..];
    let close = value.find(quote)?;
    Some(value[..close].to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Family {
    Utf8,
    Latin1,
    Ascii,
    Rs(&'static encoding_rs::Encoding),
}

impl Family {
    fn name(self) -> &'static str {
        match self {
            Family::Utf8 => "UTF-8",
            Family::Latin1 => "ISO-8859-1",
            Family::Ascii => "US-ASCII",
            Family::Rs(e) if e == encoding_rs::UTF_16LE || e == encoding_rs::UTF_16BE => "UTF-16",
            Family::Rs(e) => e.name(),
        }
    }
}

fn family_for(label: &str) -> Result<Family> {
    let valid = label
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid {
        return Err(crate::error::wf(format!(
            "'{label}' is not a valid encoding name"
        )));
    }
    let lower = label.to_ascii_lowercase();
    Ok(match lower.as_str() {
        "utf-8" | "utf8" => Family::Utf8,
        // The WHATWG tables map these to windows-1252, which differs from
        // ISO 8859-1 in 0x80 to 0x9F.
        "iso-8859-1" | "iso_8859-1" | "latin1" | "l1" | "iso-ir-100" | "cp819" | "ibm819"
        | "iso8859-1" => Family::Latin1,
        "us-ascii" | "ascii" | "iso646-us" => Family::Ascii,
        "utf-16" | "utf16" | "iso-10646-ucs-2" | "ucs-2" => Family::Rs(encoding_rs::UTF_16LE),
        _ => match encoding_rs::Encoding::for_label_no_replacement(lower.as_bytes()) {
            Some(e) if e == encoding_rs::UTF_8 => Family::Utf8,
            Some(e) => Family::Rs(e),
            None => return Err(encoding(format!("encoding '{label}' is not supported"))),
        },
    })
}

/// A reader that decodes a non-UTF-8 entity into UTF-8.
struct Decoding<R> {
    inner: R,
    family: Family,
    decoder: Option<encoding_rs::Decoder>,
    input: Vec<u8>,
    filled: usize,
    out: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl<R: Read> Decoding<R> {
    fn new(inner: R, family: Family) -> Self {
        let decoder = match family {
            Family::Rs(e) => Some(e.new_decoder_without_bom_handling()),
            _ => None,
        };
        Self {
            inner,
            family,
            decoder,
            input: vec![0; 16 << 10],
            filled: 0,
            out: Vec::new(),
            pos: 0,
            eof: false,
        }
    }

    fn refill(&mut self) -> io::Result<()> {
        while self.pos >= self.out.len() && !(self.eof && self.filled == 0) {
            if !self.eof {
                let n = self.inner.read(&mut self.input[self.filled..])?;
                self.eof = n == 0;
                self.filled += n;
            }
            self.out.clear();
            self.pos = 0;
            let bytes = &self.input[..self.filled];
            let consumed = match (&mut self.decoder, self.family) {
                (Some(d), _) => {
                    let cap = d
                        .max_utf8_buffer_length_without_replacement(bytes.len())
                        .unwrap_or(bytes.len() * 3 + 16);
                    self.out.resize(cap, 0);
                    let (res, read, written) =
                        d.decode_to_utf8_without_replacement(bytes, &mut self.out, self.eof);
                    self.out.truncate(written);
                    if let encoding_rs::DecoderResult::Malformed(..) = res {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "the input has bytes that are invalid in its encoding",
                        ));
                    }
                    read
                }
                (None, Family::Ascii) => {
                    if let Some(b) = bytes.iter().find(|b| **b > 0x7F) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("byte {b:#x} is not US-ASCII"),
                        ));
                    }
                    self.out.extend_from_slice(bytes);
                    bytes.len()
                }
                (None, _) => {
                    for &b in bytes {
                        let mut tmp = [0; 4];
                        self.out
                            .extend_from_slice(char::from(b).encode_utf8(&mut tmp).as_bytes());
                    }
                    bytes.len()
                }
            };
            self.input.copy_within(consumed..self.filled, 0);
            self.filled -= consumed;
            if self.eof && consumed == 0 && self.out.is_empty() {
                if self.filled > 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the input ends inside a character",
                    ));
                }
                break;
            }
        }
        Ok(())
    }
}

impl<R: Read> Read for Decoding<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}

impl<R: Read> BufRead for Decoding<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.refill()?;
        Ok(&self.out[self.pos..])
    }

    fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.out.len());
    }
}
