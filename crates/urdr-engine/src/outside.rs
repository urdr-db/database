//! Files a query reads from the folders the server opens to queries, and
//! documents it fetches from the hosts the server opens (P1-21,
//! architecture invariant 15): `fn:doc`, `fn:doc-available`,
//! `fn:unparsed-text` (with `-lines` and `-available`) and `fn:json-doc`
//! on `file:`, `https:` and `http:` URIs.
//!
//! A fetch needs the `network` grant and a host the server opens
//! ([`Sandbox::url`]): over `https:`, from public addresses, unless the
//! server names the host exactly; plain `http:` only to a host listed as
//! `http://name`. It goes through the engine's own downloader
//! ([`crate::fetch`]), which checks every redirect and every address the
//! host name resolves to the same way, and gives up after
//! [`DEFAULT_TIMEOUT`] or past the query's memory limit (32 MiB without
//! one).
//!
//! Every read asks the [`Sandbox`] first and uses only the path it gives
//! back: the user needs the `files` grant, and the file must lie in a
//! folder the server opens and outside the server's own (its `..` and
//! symbolic links resolved). Only plain files are read, never devices or
//! pipes, and none larger than the query's memory limit.
//!
//! Files are named with `file:` URIs only (`file:///data/a.xml`): a URI
//! without a scheme names a stored database, collection or document
//! (decision `collection-uris`).
//!
//! Each file or document is read when the query first asks for it, and an
//! XML one is read once per query: the same URI gives the same document
//! node. No external entity or DTD of one is read.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use std::net::IpAddr;
use std::time::Instant;

use urdr_security::access::AccessControl;
use urdr_security::sandbox::Sandbox;
use urdr_security::schema_sites::{DEFAULT_MAX_FILE_BYTES, DEFAULT_TIMEOUT, SchemaUrl};

use crate::error::{EngineError, ErrorCode};
use crate::fetch::{Gate, SchemaTls};
use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xq_exec::{DynamicError, Interrupt, Reservation};
use urdr_xq_plan::Span;

/// What reading an XML file gave.
type Parsed = Result<NodeHandle, DynamicError>;

/// The files one query may read, and the XML documents it has read.
#[derive(Debug)]
pub(crate) struct Outside {
    sandbox: Arc<Sandbox>,
    access: Arc<AccessControl>,
    user: String,
    /// The query's memory limit: no file read may be larger.
    max_bytes: Option<usize>,
    /// TLS for `https:` fetches, from the program that embeds the engine.
    tls: Option<Arc<dyn SchemaTls>>,
    /// The query's interrupt, which file bytes are counted against
    /// ([`Outside::count_memory_in`]).
    interrupt: OnceLock<Interrupt>,
    /// The XML documents read so far, by URI, each with the memory it
    /// holds for the rest of the query.
    docs: Mutex<HashMap<String, (Parsed, Option<Reservation>)>>,
}

/// Why a file could not be read.
enum Failure {
    /// Not a `file:` URI this server can read.
    BadUri(String),
    /// Not open to this user's queries, missing, or not a plain file.
    Unreadable(String),
    /// Larger than the query's memory limit.
    TooLarge(String),
    /// Over the query's memory limit together with what it holds: the
    /// query is stopped.
    Total(DynamicError),
}

/// The error the text resource functions raise for a URI that names no
/// text resource: anything but a `file:`, `https:` or `http:` URI.
pub(crate) fn no_text(uri: &str) -> DynamicError {
    DynamicError::w3c(
        "FOUT1170",
        format!(
            "there is no text resource '{uri}': name a file with a file: URI, \
             or a web resource with an https: or http: URI"
        ),
        Span::default(),
    )
}

/// Whether `uri` has the `file:` scheme, in any case.
pub(crate) fn is_file_uri(uri: &str) -> bool {
    has_scheme(uri, "file:")
}

/// Whether `uri` has the `https:` or `http:` scheme, in any case.
pub(crate) fn is_web_uri(uri: &str) -> bool {
    has_scheme(uri, "https:") || has_scheme(uri, "http:")
}

fn has_scheme(uri: &str, scheme: &str) -> bool {
    uri.get(..scheme.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
}

/// The query sandbox as a gate for the downloader.
struct QueryGate<'a> {
    outside: &'a Outside,
}

impl Gate for QueryGate<'_> {
    fn check(&self, url: &str) -> Result<SchemaUrl, EngineError> {
        let o = self.outside;
        o.sandbox
            .url(&o.access, &o.user, url)
            .map(|q| q.url)
            .map_err(|e| EngineError::new(ErrorCode::PERM0001, e.to_string()))
    }

    fn address(&self, url: &SchemaUrl, address: IpAddr) -> Result<(), EngineError> {
        let o = self.outside;
        o.sandbox
            .url(&o.access, &o.user, &url.url)
            .and_then(|q| q.check_address(address))
            .map_err(|e| EngineError::new(ErrorCode::PERM0001, e.to_string()))
    }

    fn failed(&self, url: &str, why: &dyn std::fmt::Display) -> EngineError {
        EngineError::new(ErrorCode::PERM0001, format!("cannot fetch {url}: {why}"))
    }
}

impl Outside {
    pub(crate) fn new(
        sandbox: Arc<Sandbox>,
        access: Arc<AccessControl>,
        user: &str,
        max_bytes: Option<usize>,
        tls: Option<Arc<dyn SchemaTls>>,
    ) -> Self {
        Outside {
            sandbox,
            access,
            user: user.to_owned(),
            max_bytes,
            tls,
            interrupt: OnceLock::new(),
            docs: Mutex::default(),
        }
    }

    /// Counts the bytes of the files the query reads against `interrupt`'s
    /// memory limit, together with everything else the query holds. The
    /// first call wins.
    pub(crate) fn count_memory_in(&self, interrupt: &Interrupt) {
        let _ = self.interrupt.set(interrupt.clone());
    }

    /// `Some(outside)` if `uri` is a `file:`, `https:` or `http:` URI,
    /// for `outside` to read; `None` for any other URI. Such a URI with no
    /// `outside` (a query run without one) cannot be read.
    pub(crate) fn for_uri<'a>(
        outside: Option<&'a Outside>,
        uri: &str,
    ) -> Result<Option<&'a Outside>, DynamicError> {
        if !is_file_uri(uri) && !is_web_uri(uri) {
            return Ok(None);
        }
        outside.map(Some).ok_or_else(|| {
            DynamicError::w3c(
                "FODC0002",
                format!("cannot read '{uri}': no files are open to this query"),
                Span::default(),
            )
        })
    }

    /// The document node of the XML file `uri`, for `fn:doc`: the same
    /// node every time within the query.
    pub(crate) fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((got, _)) = docs.get(uri) {
            return got.clone();
        }
        let (got, held) = match self.parse(uri) {
            Ok((node, held)) => (Ok(node), held),
            Err(e) => (Err(e), None),
        };
        docs.insert(uri.to_owned(), (got.clone(), held));
        got
    }

    /// The document node of `uri`, with the memory it holds: counted as
    /// the file's size, a rough measure of its tree.
    fn parse(&self, uri: &str) -> Result<(NodeHandle, Option<Reservation>), DynamicError> {
        let (bytes, held) = self.read(uri).map_err(|f| match f {
            Failure::BadUri(why) => error("FODC0005", why),
            Failure::Unreadable(why) => error("FODC0002", why),
            Failure::TooLarge(why) => limit(why),
            Failure::Total(e) => e,
        })?;
        let options = ParseOptions {
            base_uri: Some(uri),
            ..ParseOptions::default()
        };
        let tree = parse_tree(&bytes, options)
            .map_err(|e| error("FODC0002", format!("cannot read '{uri}' as XML: {e}")))?;
        Ok((tree.root_handle(), held))
    }

    /// The bytes of the file `uri`, for `fn:json-doc` and the external
    /// entities of `fn:parse-xml`.
    pub(crate) fn bytes(&self, uri: &str) -> Result<Vec<u8>, DynamicError> {
        self.read(uri).map(|(bytes, _)| bytes).map_err(text_error)
    }

    /// The text of the file `uri`, for `fn:unparsed-text`: decoded by its
    /// byte order mark, else by `encoding`, else as UTF-8.
    pub(crate) fn text(&self, uri: &str, encoding: Option<&str>) -> Result<String, DynamicError> {
        // An unknown encoding is an error even when the file has a byte
        // order mark.
        let named = match encoding {
            Some(label) => Some(encoding_for(label).ok_or_else(|| {
                error(
                    "FOUT1190",
                    format!("the encoding '{label}' is not supported"),
                )
            })?),
            None => None,
        };
        let (bytes, _held) = self.read(uri).map_err(text_error)?;
        decode(&bytes, named).ok_or_else(|| {
            error(
                "FOUT1190",
                format!("'{uri}' is not text in the expected encoding"),
            )
        })
    }

    /// Reads the file `uri` if the sandbox allows it, and counts its
    /// bytes against the query's memory until the reservation it gives is
    /// dropped.
    fn read(&self, uri: &str) -> Result<(Vec<u8>, Option<Reservation>), Failure> {
        if is_web_uri(uri) {
            self.fetch(uri)
        } else {
            self.read_file(uri)
        }
    }

    /// Fetches `uri` from a host the sandbox opens, and counts its bytes
    /// against the query's memory.
    fn fetch(&self, uri: &str) -> Result<(Vec<u8>, Option<Reservation>), Failure> {
        let max = self.max_bytes.map_or(DEFAULT_MAX_FILE_BYTES, |m| m as u64);
        let fetched = crate::fetch::get(
            &QueryGate { outside: self },
            self.tls.as_ref(),
            uri,
            Instant::now() + DEFAULT_TIMEOUT,
            max,
        )
        .map_err(|e| Failure::Unreadable(format!("cannot read '{uri}': {}", e.message)))?;
        let reservation = match self.interrupt.get() {
            Some(i) => Some(
                i.reserve(fetched.bytes.len(), Span::default())
                    .map_err(Failure::Total)?,
            ),
            None => None,
        };
        Ok((fetched.bytes, reservation))
    }

    /// Reads the file `uri` if the sandbox allows it.
    fn read_file(&self, uri: &str) -> Result<(Vec<u8>, Option<Reservation>), Failure> {
        let path = file_path(uri).ok_or_else(|| {
            Failure::BadUri(format!(
                "'{uri}' is not a file URI this server can read: use file:///absolute/path"
            ))
        })?;
        let unreadable = |why: String| Failure::Unreadable(format!("cannot read '{uri}': {why}"));
        // Opened from the allowed folder down without following links, so
        // nothing swapped in since the check can lead out of it.
        let (file, _) = self
            .sandbox
            .open_file(&self.access, &self.user, &path)
            .map_err(|e| unreadable(e.to_string()))?;
        let size = file
            .metadata()
            .map_err(|e| unreadable(e.to_string()))?
            .len();
        let too_large = |size: u64, max: usize| {
            Failure::TooLarge(format!(
                "'{uri}' is {size} bytes, over the query memory limit of {max} bytes"
            ))
        };
        if let Some(max) = self.max_bytes
            && size > max as u64
        {
            return Err(too_large(size, max));
        }
        // Counted with what the query already holds: many files that each
        // fit may not fit together.
        let over = |e: DynamicError| Failure::Total(e);
        let mut reservation = match self.interrupt.get() {
            Some(i) => Some(
                i.reserve(usize::try_from(size).unwrap_or(usize::MAX), Span::default())
                    .map_err(over)?,
            ),
            None => None,
        };
        let cap = self.max_bytes.map_or(u64::MAX, |m| m as u64 + 1);
        let mut bytes = Vec::new();
        file.take(cap)
            .read_to_end(&mut bytes)
            .map_err(|e| unreadable(e.to_string()))?;
        if let Some(max) = self.max_bytes
            && bytes.len() > max
        {
            return Err(too_large(bytes.len() as u64, max));
        }
        // The file may have grown since its size was read.
        if let Some(r) = &mut reservation
            && let Some(more) = (bytes.len() as u64).checked_sub(size).filter(|m| *m > 0)
        {
            r.grow(usize::try_from(more).unwrap_or(usize::MAX), Span::default())
                .map_err(over)?;
        }
        Ok((bytes, reservation))
    }
}

fn error(code: &'static str, message: String) -> DynamicError {
    DynamicError::w3c(code, message, Span::default())
}

fn limit(message: String) -> DynamicError {
    DynamicError::urdr("LIMT0001", message, Span::default())
}

fn text_error(f: Failure) -> DynamicError {
    match f {
        Failure::BadUri(why) | Failure::Unreadable(why) => error("FOUT1170", why),
        Failure::TooLarge(why) => limit(why),
        Failure::Total(e) => e,
    }
}

/// The local path a `file:` URI names: `file:///p`, `file://localhost/p`
/// or `file:/p`, percent-escapes decoded. `None` for another host, a
/// relative path, a query or fragment, or an escape that does not decode.
fn file_path(uri: &str) -> Option<PathBuf> {
    if !is_file_uri(uri) {
        return None;
    }
    let rest = &uri[5..];
    if rest.contains(['?', '#']) {
        return None;
    }
    let path = match rest.strip_prefix("//") {
        Some(after) => {
            let (host, path) = after.split_at(after.find('/').unwrap_or(after.len()));
            if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
                return None;
            }
            path
        }
        None => rest,
    };
    if !path.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(path)?;
    if decoded.contains('\0') {
        return None;
    }
    Some(PathBuf::from(local(&decoded)))
}

/// On Windows, `/C:/data` is the drive path `C:/data`.
#[cfg(windows)]
fn local(path: &str) -> &str {
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        &path[1..]
    } else {
        path
    }
}

#[cfg(not(windows))]
fn local(path: &str) -> &str {
    path
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The encoding a label names. `UTF-16` without a byte order mark is big
/// endian (RFC 2781), where the WHATWG labels read it as little endian.
fn encoding_for(label: &str) -> Option<&'static encoding_rs::Encoding> {
    let label = label.trim();
    if label.eq_ignore_ascii_case("utf-16") {
        return Some(encoding_rs::UTF_16BE);
    }
    encoding_rs::Encoding::for_label(label.as_bytes())
}

/// Decodes text: a byte order mark wins, then `named`, then UTF-8. `None`
/// if the bytes do not decode.
fn decode(bytes: &[u8], named: Option<&'static encoding_rs::Encoding>) -> Option<String> {
    let (encoding, skip) =
        encoding_rs::Encoding::for_bom(bytes).unwrap_or((named.unwrap_or(encoding_rs::UTF_8), 0));
    let (text, had_errors) = encoding.decode_without_bom_handling(&bytes[skip..]);
    (!had_errors).then(|| text.into_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    #[test]
    fn file_uris() {
        let p = |u: &str| file_path(u).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(p("file:///data/a.xml").as_deref(), Some("/data/a.xml"));
        assert_eq!(p("FILE:///data/a.xml").as_deref(), Some("/data/a.xml"));
        assert_eq!(p("file:/data/a.xml").as_deref(), Some("/data/a.xml"));
        assert_eq!(
            p("file://localhost/data/a%20b.xml").as_deref(),
            Some("/data/a b.xml")
        );
        assert_eq!(
            p("file:///data/%C3%BArdr.xml").as_deref(),
            Some("/data/úrdr.xml")
        );
        for bad in [
            "file://server/share/a.xml",
            "file:a.xml",
            "file:///a.xml?x=1",
            "file:///a.xml#top",
            "file:///a%2",
            "file:///a%00b",
            "http://example.org/a.xml",
            "db/coll/a.xml",
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn decoding() {
        assert_eq!(decode(b"\xEF\xBB\xBFa", None).unwrap(), "a");
        assert_eq!(decode(b"\xFF\xFEa\0", None).unwrap(), "a");
        assert_eq!(decode(b"\0a", encoding_for("UTF-16")).unwrap(), "a");
        assert_eq!(decode(b"\xE9", encoding_for("iso-8859-1")).unwrap(), "é");
        assert!(decode(b"\xE9", None).is_none());
        assert!(encoding_for("klingon").is_none());
    }
}
