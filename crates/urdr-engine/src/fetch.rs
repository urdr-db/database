//! Downloading schemas from the web (package SA-08, decision
//! `schema-sources`).
//!
//! A small HTTP/1.1 client over TLS that does one thing: `GET` a document
//! from a site the administrator listed. It is our own so the safety
//! checks sit in one short path:
//!
//! - every address, the first and each redirect, passes
//!   [`SchemaSites::check`] (`https:` only, listed host), or
//!   [`SchemaSites::check_with`] to allow plain `http:` too when the user
//!   who asked agreed to it;
//! - the host name is resolved once, every address it gives must pass
//!   [`SchemaSites::check_address`] (no loopback, private, link-local or
//!   other internal addresses), and the connection goes to one of those
//!   checked addresses, never to the name again;
//! - TLS, with the certificate checked for the host name, comes from the
//!   program that embeds the engine through [`SchemaTls`] (the server's
//!   is rustls with the system's roots), so the engine links no TLS
//!   library; without one, nothing is downloaded;
//! - the whole download, redirects included, must finish within the time
//!   limit, and the body may not grow past the size limit, whether the
//!   server announces its length, sends it in chunks or just closes.
//!
//! Compressed answers are not asked for and are refused, so the size
//! limit counts the bytes that are kept.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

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

/// A byte stream in both directions, such as a TLS connection.
pub trait SchemaStream: Read + Write + Send {}

impl<T: Read + Write + Send> SchemaStream for T {}

/// TLS for schema downloads: wraps a TCP connection the engine opened to
/// an address it checked. The implementation must check the server's
/// certificate for `host`. The engine sets the socket's timeouts itself,
/// on `tcp` before it is wrapped and on its own handle to the same socket.
pub trait SchemaTls: Send + Sync + std::fmt::Debug {
    /// The TLS connection over `tcp` to `host`, a name or an IP address
    /// (IPv6 without brackets).
    ///
    /// # Errors
    /// What setting up the connection fails with; the handshake itself
    /// may run on the first read or write.
    fn wrap(&self, tcp: TcpStream, host: &str) -> std::io::Result<Box<dyn SchemaStream>>;
}

/// The schema sites and the TLS to download over.
#[derive(Debug)]
pub(crate) struct Fetcher {
    /// Replaced whole when an administrator changes the list.
    sites: RwLock<SchemaSites>,
    tls: Option<Arc<dyn SchemaTls>>,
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
    pub(crate) fn new(sites: SchemaSites, tls: Option<Arc<dyn SchemaTls>>) -> Self {
        Self {
            sites: RwLock::new(sites),
            tls,
        }
    }

    /// The sites as they are now.
    pub(crate) fn sites(&self) -> SchemaSites {
        self.sites.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Puts `sites` in place of the list.
    pub(crate) fn set_sites(&self, sites: SchemaSites) {
        *self.sites.write().unwrap_or_else(|e| e.into_inner()) = sites;
    }

    /// Checks `url` without downloading it: `urdr:PERM0001` if it is not
    /// an `https:` address (or, with `plain_http`, an `http:` one) on a
    /// listed site.
    pub(crate) fn check(&self, url: &str, plain_http: bool) -> Result<SchemaUrl, EngineError> {
        self.sites().check_with(url, plain_http).map_err(denied)
    }

    /// Downloads `url`, following up to [`MAX_REDIRECTS`] redirects.
    ///
    /// # Errors
    /// `urdr:PERM0001` if an address on the way is not allowed;
    /// `urdr:SCHM0001` if the download fails, is too large or too slow.
    pub(crate) fn get(&self, url: &str, plain_http: bool) -> Result<Fetched, EngineError> {
        // One list for the whole download, redirects included.
        let sites = self.sites();
        let limits = sites.limits();
        let gate = SchemaGate {
            sites: &sites,
            plain_http,
        };
        get(
            &gate,
            self.tls.as_ref(),
            url,
            Instant::now() + limits.timeout,
            limits.max_file_bytes,
        )
    }
}

/// What a download may reach, and how its failures read: the schema
/// sites for schema downloads, the query sandbox for queries.
pub(crate) trait Gate {
    /// Checks an address, the first or one redirected to.
    fn check(&self, url: &str) -> Result<SchemaUrl, EngineError>;
    /// Checks one address `url`'s host resolved to.
    fn address(&self, url: &SchemaUrl, address: IpAddr) -> Result<(), EngineError>;
    /// The error for a download of `url` that failed for `why`.
    fn failed(&self, url: &str, why: &dyn std::fmt::Display) -> EngineError;
}

struct SchemaGate<'a> {
    sites: &'a SchemaSites,
    plain_http: bool,
}

impl Gate for SchemaGate<'_> {
    fn check(&self, url: &str) -> Result<SchemaUrl, EngineError> {
        self.sites.check_with(url, self.plain_http).map_err(denied)
    }

    fn address(&self, url: &SchemaUrl, address: IpAddr) -> Result<(), EngineError> {
        self.sites.check_address(url, address).map_err(denied)
    }

    fn failed(&self, url: &str, why: &dyn std::fmt::Display) -> EngineError {
        failed(url, why)
    }
}

/// Downloads `url` through `gate`, following up to [`MAX_REDIRECTS`]
/// redirects, each checked by `gate`, until `deadline`, keeping at most
/// `max` bytes. `tls` makes `https:` connections; without it only plain
/// `http:` works.
///
/// # Errors
/// What `gate` refuses, or `gate`'s failure for a download that fails, is
/// too large or too slow.
pub(crate) fn get(
    gate: &dyn Gate,
    tls: Option<&Arc<dyn SchemaTls>>,
    url: &str,
    deadline: Instant,
    max: u64,
) -> Result<Fetched, EngineError> {
    let mut current = gate.check(url)?;
    for _ in 0..=MAX_REDIRECTS {
        match once(gate, tls, &current, deadline, max)? {
            Reply::Body(bytes) => {
                return Ok(Fetched {
                    url: current.url,
                    bytes,
                });
            }
            Reply::Redirect(location) => {
                let next = resolve_reference(&location, &current.url)
                    .ok_or_else(|| gate.failed(url, &format!("bad redirect to {location:?}")))?;
                current = gate.check(&next)?;
            }
        }
    }
    Err(gate.failed(url, &format!("more than {MAX_REDIRECTS} redirects")))
}

fn once(
    gate: &dyn Gate,
    tls: Option<&Arc<dyn SchemaTls>>,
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
            gate.failed(url, &"the site took too long to answer")
        } else {
            gate.failed(url, &e)
        }
    };
    let addresses: Vec<SocketAddr> = (target.host.as_str(), target.port)
        .to_socket_addrs()
        .map_err(|e| gate.failed(url, &format!("cannot look up {}: {e}", target.host)))?
        .collect();
    if addresses.is_empty() {
        return Err(gate.failed(url, &format!("{} has no address", target.host)));
    }
    // Every address must be allowed, not only the one used: a name
    // that resolves inside the server's network is refused outright.
    for a in &addresses {
        gate.address(target, a.ip())?;
    }
    let mut last = None;
    let mut tcp = None;
    for (i, a) in addresses.iter().enumerate() {
        let left = remaining(deadline).ok_or_else(|| io(timed_out()))?;
        // Leave the later addresses their share of the time: an
        // address that never answers (on Windows, even one that
        // refuses, such as `::1` for `localhost` when only IPv4
        // listens) must not use up the whole download's deadline.
        let tries_left = u32::try_from(addresses.len() - i).unwrap_or(u32::MAX);
        let wait = (left / tries_left).clamp(Duration::from_millis(1), CONNECT_TIMEOUT);
        match TcpStream::connect_timeout(a, wait) {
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
    // On the connection's own handle too: on Windows a timeout set on
    // the clone below does not reach reads made through `tcp`, so
    // without this a site that never answers holds the download past
    // its limit. Each read then waits at most the time left now, and
    // Deadline refuses to start one after the deadline.
    let left = remaining(deadline).ok_or_else(|| io(timed_out()))?;
    tcp.set_read_timeout(Some(left)).map_err(io)?;
    tcp.set_write_timeout(Some(left)).map_err(io)?;
    let sock = tcp.try_clone().map_err(io)?;
    let inner: Box<dyn SchemaStream> = if target.secure {
        let tls =
            tls.ok_or_else(|| gate.failed(url, &"this program cannot make HTTPS connections"))?;
        tls.wrap(tcp, &target.host)
            .map_err(|e| gate.failed(url, &e))?
    } else {
        // Plain http:, which the gate allowed.
        Box::new(tcp)
    };
    let mut stream = Deadline {
        inner,
        sock,
        deadline,
    };
    let default_port = if target.secure { 443 } else { 80 };
    let host_header = match (target.host.contains(':'), target.port) {
        (true, p) if p == default_port => format!("[{}]", target.host),
        (true, p) => format!("[{}]:{p}", target.host),
        (false, p) if p == default_port => target.host.clone(),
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
    let head = parse_head(&head).map_err(|e| gate.failed(url, &e))?;
    if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
        let location = head
            .location
            .ok_or_else(|| gate.failed(url, &"a redirect without a Location"))?;
        return Ok(Reply::Redirect(location));
    }
    if head.status != 200 {
        return Err(gate.failed(
            url,
            &format!("the site answered {} {}", head.status, head.reason),
        ));
    }
    if head
        .content_encoding
        .as_deref()
        .is_some_and(|e| !e.eq_ignore_ascii_case("identity"))
    {
        return Err(gate.failed(url, &"the site sent a compressed answer"));
    }
    let too_large = || {
        gate.failed(
            url,
            &format!("the document is larger than the limit of {max} bytes"),
        )
    };
    let body = match (head.chunked, head.content_length) {
        (true, _) => read_chunked(&mut reader, max).map_err(|e| match e {
            BodyError::TooLarge => too_large(),
            BodyError::Bad(why) => gate.failed(url, &why),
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

fn timed_out() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "time limit reached")
}

fn remaining(deadline: Instant) -> Option<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    (!left.is_zero()).then_some(left)
}

/// A stream whose every read and write must end by `deadline`.
struct Deadline {
    inner: Box<dyn SchemaStream>,
    /// The same socket, to set its timeouts.
    sock: TcpStream,
    deadline: Instant,
}

impl Deadline {
    fn arm(&mut self) -> std::io::Result<()> {
        let left = remaining(self.deadline).ok_or_else(timed_out)?;
        self.sock.set_read_timeout(Some(left))?;
        self.sock.set_write_timeout(Some(left))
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
