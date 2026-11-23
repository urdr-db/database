//! Downloading schemas from the web (package SA-08, decision
//! `schema-sources`).
//!
//! A small HTTP/1.1 client over TLS that does one thing: `GET` a document
//! from a site the administrator listed. It is our own so the safety
//! checks sit in one short path:
//!
//! - every address, the first and each redirect, passes
//!   [`SchemaSites::check`] (`https:` only, listed host);
//! - the host name is resolved once, every address it gives must pass
//!   [`SchemaSites::check_address`] (no loopback, private, link-local or
//!   other internal addresses), and the connection goes to one of those
//!   checked addresses, never to the name again;
//! - certificates are checked against the system's roots (and any the
//!   embedder adds), with the host name;
//! - the whole download, redirects included, must finish within the time
//!   limit, and the body may not grow past the size limit, whether the
//!   server announces its length, sends it in chunks or just closes.
//!
//! Compressed answers are not asked for and are refused, so the size
//! limit counts the bytes that are kept.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use urdr_security::schema_sites::{MAX_REDIRECTS, SchemaSites, SchemaUrl};
use urdr_xml_parse::uri::resolve_reference;

use crate::error::{EngineError, ErrorCode};

/// Longest status line and headers together.
const MAX_HEAD_BYTES: usize = 16 * 1024;
/// Longest wait for one connection to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// What a download gave.
#[derive(Debug)]
pub(crate) struct Fetched {
    /// The address the document came from, after redirects.
    pub(crate) url: String,
    pub(crate) bytes: Vec<u8>,
}

/// The schema sites, and the TLS setup built on first use.
#[derive(Debug)]
pub(crate) struct Fetcher {
    /// Replaced whole when an administrator changes the list.
    sites: RwLock<SchemaSites>,
    extra_roots: Vec<CertificateDer<'static>>,
    tls: OnceLock<Result<Arc<ClientConfig>, String>>,
}

enum Reply {
    Body(Vec<u8>),
    Redirect(String),
}

fn denied(e: impl std::fmt::Display) -> EngineError {
    EngineError::new(ErrorCode::PERM0001, e.to_string())
}

fn failed(url: &str, why: impl std::fmt::Display) -> EngineError {
    EngineError::new(
        ErrorCode::SCHM0001,
        format!("the schema {url} could not be downloaded: {why}"),
    )
}

impl Fetcher {
    pub(crate) fn new(sites: SchemaSites) -> Self {
        Self {
            sites: RwLock::new(sites),
            extra_roots: Vec::new(),
            tls: OnceLock::new(),
        }
    }

    /// Also trusts the certificates in `pem` as roots.
    pub(crate) fn with_roots_pem(mut self, pem: &[u8]) -> Result<Self, EngineError> {
        let certs = CertificateDer::pem_slice_iter(pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| EngineError::new(ErrorCode::SCHM0001, format!("bad certificate: {e}")))?;
        if certs.is_empty() {
            return Err(EngineError::new(
                ErrorCode::SCHM0001,
                "no certificate in the PEM text",
            ));
        }
        self.extra_roots.extend(certs);
        Ok(self)
    }

    /// The sites as they are now.
    pub(crate) fn sites(&self) -> SchemaSites {
        self.sites.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Puts `sites` in place of the list.
    pub(crate) fn set_sites(&self, sites: SchemaSites) {
        *self.sites.write().unwrap_or_else(|e| e.into_inner()) = sites;
    }

    fn tls(&self) -> Result<Arc<ClientConfig>, String> {
        self.tls
            .get_or_init(|| {
                let mut roots = RootCertStore::empty();
                let native = rustls_native_certs::load_native_certs();
                for cert in native.certs {
                    // A system certificate rustls cannot read is skipped,
                    // as browsers do.
                    let _ = roots.add(cert);
                }
                for cert in &self.extra_roots {
                    roots
                        .add(cert.clone())
                        .map_err(|e| format!("bad extra root certificate: {e}"))?;
                }
                if roots.is_empty() {
                    return Err("the system has no trusted root certificates".to_owned());
                }
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                let config = ClientConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .map_err(|e| e.to_string())?
                    .with_root_certificates(roots)
                    .with_no_client_auth();
                Ok(Arc::new(config))
            })
            .clone()
    }

    /// Checks `url` without downloading it: `urdr:PERM0001` if it is not
    /// an `https:` address on a listed site.
    pub(crate) fn check(&self, url: &str) -> Result<SchemaUrl, EngineError> {
        self.sites().check(url).map_err(denied)
    }

    /// Downloads `url`, following up to [`MAX_REDIRECTS`] redirects.
    ///
    /// # Errors
    /// `urdr:PERM0001` if an address on the way is not allowed;
    /// `urdr:SCHM0001` if the download fails, is too large or too slow.
    pub(crate) fn get(&self, url: &str) -> Result<Fetched, EngineError> {
        // One list for the whole download, redirects included.
        let sites = self.sites();
        let limits = sites.limits();
        let deadline = Instant::now() + limits.timeout;
        let mut current = sites.check(url).map_err(denied)?;
        for _ in 0..=MAX_REDIRECTS {
            match self.once(&sites, &current, deadline, limits.max_file_bytes)? {
                Reply::Body(bytes) => {
                    return Ok(Fetched {
                        url: current.url,
                        bytes,
                    });
                }
                Reply::Redirect(location) => {
                    let next = resolve_reference(&location, &current.url)
                        .ok_or_else(|| failed(url, format!("bad redirect to {location:?}")))?;
                    current = sites.check(&next).map_err(denied)?;
                }
            }
        }
        Err(failed(url, format!("more than {MAX_REDIRECTS} redirects")))
    }

    fn once(
        &self,
        sites: &SchemaSites,
        target: &SchemaUrl,
        deadline: Instant,
        max: u64,
    ) -> Result<Reply, EngineError> {
        let url = target.url.as_str();
        let io = |e: std::io::Error| {
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) {
                failed(url, "the site took too long to answer")
            } else {
                failed(url, e)
            }
        };
        let addresses: Vec<SocketAddr> = (target.host.as_str(), target.port)
            .to_socket_addrs()
            .map_err(|e| failed(url, format!("cannot look up {}: {e}", target.host)))?
            .collect();
        if addresses.is_empty() {
            return Err(failed(url, format!("{} has no address", target.host)));
        }
        // Every address must be allowed, not only the one used: a name
        // that resolves inside the server's network is refused outright.
        for a in &addresses {
            sites.check_address(target, a.ip()).map_err(denied)?;
        }
        let mut last = None;
        let mut tcp = None;
        for a in &addresses {
            let left = remaining(deadline).ok_or_else(|| io(timed_out()))?;
            match TcpStream::connect_timeout(a, left.min(CONNECT_TIMEOUT)) {
                Ok(s) => {
                    tcp = Some(s);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        let tcp = match tcp {
            Some(t) => t,
            None => return Err(io(last.unwrap_or_else(timed_out))),
        };
        let config = self.tls().map_err(|e| failed(url, e))?;
        let name = ServerName::try_from(target.host.clone())
            .map_err(|e| failed(url, format!("bad host name: {e}")))?;
        let conn = ClientConnection::new(config, name).map_err(|e| failed(url, e))?;
        let mut stream = Deadline {
            inner: StreamOwned::new(conn, tcp),
            deadline,
        };
        let host_header = match (target.host.contains(':'), target.port) {
            (true, 443) => format!("[{}]", target.host),
            (true, p) => format!("[{}]:{p}", target.host),
            (false, 443) => target.host.clone(),
            (false, p) => format!("{}:{p}", target.host),
        };
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: urdr/{}\r\n\
             Accept: application/xml, text/xml, */*;q=0.5\r\nAccept-Encoding: identity\r\n\
             Connection: close\r\n\r\n",
            target.path,
            env!("CARGO_PKG_VERSION"),
        );
        stream.write_all(request.as_bytes()).map_err(io)?;
        stream.flush().map_err(io)?;
        let mut reader = BufReader::new(stream);
        let head = read_head(&mut reader).map_err(io)?;
        let head = parse_head(&head).map_err(|e| failed(url, e))?;
        if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
            let location = head
                .location
                .ok_or_else(|| failed(url, "a redirect without a Location"))?;
            return Ok(Reply::Redirect(location));
        }
        if head.status != 200 {
            return Err(failed(
                url,
                format!("the site answered {} {}", head.status, head.reason),
            ));
        }
        if head
            .content_encoding
            .as_deref()
            .is_some_and(|e| !e.eq_ignore_ascii_case("identity"))
        {
            return Err(failed(url, "the site sent a compressed answer"));
        }
        let too_large = || {
            failed(
                url,
                format!("the document is larger than the limit of {max} bytes"),
            )
        };
        let body = match (head.chunked, head.content_length) {
            (true, _) => read_chunked(&mut reader, max).map_err(|e| match e {
                BodyError::TooLarge => too_large(),
                BodyError::Bad(why) => failed(url, why),
                BodyError::Io(e) => io(e),
            })?,
            (false, Some(n)) => {
                if n > max {
                    return Err(too_large());
                }
                let mut body = vec![0; usize::try_from(n).map_err(|_| too_large())?];
                reader.read_exact(&mut body).map_err(io)?;
                body
            }
            (false, None) => {
                let mut body = Vec::new();
                let read = (&mut reader).take(max + 1).read_to_end(&mut body);
                match read {
                    Ok(_) => {}
                    // Many servers close without TLS's close_notify; a
                    // cut-short document then fails as a schema.
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {}
                    Err(e) => return Err(io(e)),
                }
                if body.len() as u64 > max {
                    return Err(too_large());
                }
                body
            }
        };
        Ok(Reply::Body(body))
    }
}

fn timed_out() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "time limit reached")
}

fn remaining(deadline: Instant) -> Option<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    (!left.is_zero()).then_some(left)
}

/// A TLS stream whose every read and write must end by `deadline`.
struct Deadline {
    inner: StreamOwned<ClientConnection, TcpStream>,
    deadline: Instant,
}

impl Deadline {
    fn arm(&mut self) -> std::io::Result<()> {
        let left = remaining(self.deadline).ok_or_else(timed_out)?;
        self.inner.sock.set_read_timeout(Some(left))?;
        self.inner.sock.set_write_timeout(Some(left))
    }
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.arm()?;
        self.inner.read(buf)
    }
}

impl Write for Deadline {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.arm()?;
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.arm()?;
        self.inner.flush()
    }
}

/// Reads one line ending in `\n`, of at most `max` bytes.
fn read_line(reader: &mut impl BufRead, max: usize) -> std::io::Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the connection closed mid-answer",
            ));
        }
        let (take, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        if line.len() + take > max {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the answer's header lines are too long",
            ));
        }
        line.extend_from_slice(&buf[..take]);
        reader.consume(take);
        if done {
            return Ok(line);
        }
    }
}

/// The status line and headers, up to the empty line.
fn read_head(reader: &mut impl BufRead) -> std::io::Result<Vec<Vec<u8>>> {
    let mut lines = Vec::new();
    let mut total = 0;
    loop {
        let line = read_line(reader, MAX_HEAD_BYTES - total)?;
        total += line.len();
        let line = trim_eol(line);
        if line.is_empty() {
            return Ok(lines);
        }
        lines.push(line);
    }
}

fn trim_eol(mut line: Vec<u8>) -> Vec<u8> {
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    line
}

#[derive(Debug, Default)]
struct Head {
    status: u16,
    reason: String,
    content_length: Option<u64>,
    chunked: bool,
    location: Option<String>,
    content_encoding: Option<String>,
}

fn parse_head(lines: &[Vec<u8>]) -> Result<Head, String> {
    let bad = || "the site's answer is not HTTP".to_owned();
    let (status_line, headers) = lines.split_first().ok_or_else(bad)?;
    let status_line = std::str::from_utf8(status_line).map_err(|_| bad())?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(bad());
    }
    let status = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(bad)?;
    let mut head = Head {
        status,
        reason: parts.next().unwrap_or("").to_owned(),
        ..Head::default()
    };
    for line in headers {
        let line = String::from_utf8_lossy(line);
        let Some((name, value)) = line.split_once(':') else {
            return Err(bad());
        };
        if name.is_empty() || name.ends_with([' ', '\t']) {
            return Err(bad());
        }
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => {
                let n = value
                    .parse::<u64>()
                    .map_err(|_| "a bad Content-Length".to_owned())?;
                if head.content_length.is_some_and(|m| m != n) {
                    return Err("two different Content-Lengths".to_owned());
                }
                head.content_length = Some(n);
            }
            "transfer-encoding" => {
                let codings: Vec<String> = value
                    .split(',')
                    .map(|c| c.trim().to_ascii_lowercase())
                    .filter(|c| !c.is_empty())
                    .collect();
                if codings.iter().any(|c| c != "chunked") || codings.is_empty() {
                    return Err(format!("an unsupported Transfer-Encoding {value:?}"));
                }
                head.chunked = true;
            }
            "location" => head.location = Some(value.to_owned()),
            "content-encoding" => head.content_encoding = Some(value.to_owned()),
            _ => {}
        }
    }
    Ok(head)
}

#[derive(Debug)]
enum BodyError {
    TooLarge,
    Bad(String),
    Io(std::io::Error),
}

impl From<std::io::Error> for BodyError {
    fn from(e: std::io::Error) -> Self {
        BodyError::Io(e)
    }
}

/// A body in chunked transfer coding, of at most `max` bytes.
fn read_chunked(reader: &mut impl BufRead, max: u64) -> Result<Vec<u8>, BodyError> {
    let mut body = Vec::new();
    loop {
        let line = trim_eol(read_line(reader, 1024)?);
        let line = String::from_utf8_lossy(&line);
        let size = line.split(';').next().unwrap_or("").trim();
        let size = u64::from_str_radix(size, 16)
            .map_err(|_| BodyError::Bad("a bad chunk size".to_owned()))?;
        if size == 0 {
            // Trailer fields, up to the empty line.
            let mut total = 0;
            loop {
                let line = trim_eol(read_line(reader, MAX_HEAD_BYTES)?);
                total += line.len();
                if line.is_empty() {
                    return Ok(body);
                }
                if total > MAX_HEAD_BYTES {
                    return Err(BodyError::Bad("too many trailer fields".to_owned()));
                }
            }
        }
        if (body.len() as u64).saturating_add(size) > max {
            return Err(BodyError::TooLarge);
        }
        let start = body.len();
        body.resize(
            start + usize::try_from(size).map_err(|_| BodyError::TooLarge)?,
            0,
        );
        reader.read_exact(&mut body[start..])?;
        let end = read_line(reader, 2)
            .map(trim_eol)
            .map_err(|_| BodyError::Bad("a chunk longer than its size".to_owned()))?;
        if !end.is_empty() {
            return Err(BodyError::Bad("a chunk longer than its size".to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn head(text: &str) -> Result<Head, String> {
        let lines: Vec<Vec<u8>> = text.split("\r\n").map(|l| l.as_bytes().to_vec()).collect();
        parse_head(&lines)
    }

    #[test]
    fn heads() {
        let h =
            head("HTTP/1.1 200 OK\r\nContent-Length: 12\r\nContent-Type: application/xml").unwrap();
        assert_eq!(
            (h.status, h.content_length, h.chunked),
            (200, Some(12), false)
        );
        let h = head("HTTP/1.1 301 Moved\r\nLocation: /b").unwrap();
        assert_eq!(h.location.as_deref(), Some("/b"));
        assert!(
            head("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked")
                .unwrap()
                .chunked
        );
        assert!(head("HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked").is_err());
        assert!(head("HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2").is_err());
        assert!(head("HTTP/1.1 200 OK\r\nContent-Length : 1").is_err());
        assert!(head("SSH-2.0 hello").is_err());
    }

    #[test]
    fn chunked_bodies() {
        let mut r = &b"4\r\nWiki\r\n5;x=y\r\npedia\r\n0\r\nT: v\r\n\r\n"[..];
        assert_eq!(read_chunked(&mut r, 100).unwrap(), b"Wikipedia");
        let mut r = &b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n"[..];
        assert!(matches!(read_chunked(&mut r, 8), Err(BodyError::TooLarge)));
        let mut r = &b"ffffffffffffffff\r\n"[..];
        assert!(matches!(read_chunked(&mut r, 8), Err(BodyError::TooLarge)));
        let mut r = &b"2\r\nabc\r\n0\r\n\r\n"[..];
        assert!(matches!(read_chunked(&mut r, 8), Err(BodyError::Bad(_))));
        let mut r = &b"4\r\nWiki\r\nfffffffffffffffd\r\n"[..];
        assert!(matches!(read_chunked(&mut r, 8), Err(BodyError::TooLarge)));
        let mut r = &b"zz\r\n"[..];
        assert!(matches!(read_chunked(&mut r, 8), Err(BodyError::Bad(_))));
    }

    #[test]
    fn long_header_lines_fail() {
        let long = format!(
            "HTTP/1.1 200 OK\r\nX: {}\r\n\r\n",
            "a".repeat(MAX_HEAD_BYTES)
        );
        let mut r = long.as_bytes();
        assert!(read_head(&mut r).is_err());
    }
}
