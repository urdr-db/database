//! A minimal HTTP/1.0 client for a reference server on the local machine.
//!
//! HTTP/1.0 keeps it simple: one request per connection, and the server
//! marks the end of the body by closing the connection, so there is no
//! chunked encoding to undo. Plain HTTP only.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::ProcessorError;

/// A server at `http://host:port`, with HTTP basic authentication.
#[derive(Debug, Clone)]
pub(crate) struct Server {
    host: String,
    port: u16,
    auth: String,
}

impl Server {
    /// Parses `http://host:port` (port 80 if missing).
    pub(crate) fn new(url: &str, user: &str, password: &str) -> Result<Self, ProcessorError> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| ProcessorError(format!("{url}: only http:// URLs are supported")))?;
        let hostport = rest.split('/').next().unwrap_or(rest);
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (
                h.to_owned(),
                p.parse()
                    .map_err(|_| ProcessorError(format!("{url}: bad port")))?,
            ),
            None => (hostport.to_owned(), 80),
        };
        Ok(Self {
            host,
            port,
            auth: base64(format!("{user}:{password}").as_bytes()),
        })
    }

    /// Sends a request and returns the status code and body.
    pub(crate) fn request(
        &self,
        method: &str,
        path: &str,
        content_type: &str,
        body: &[u8],
    ) -> Result<(u16, Vec<u8>), ProcessorError> {
        let err = |e: std::io::Error| ProcessorError(format!("{}:{}: {e}", self.host, self.port));
        let mut s = TcpStream::connect((self.host.as_str(), self.port)).map_err(err)?;
        s.set_read_timeout(Some(Duration::from_secs(600)))
            .map_err(err)?;
        let head = format!(
            "{method} {path} HTTP/1.0\r\nHost: {}:{}\r\nAuthorization: Basic {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
            self.host,
            self.port,
            self.auth,
            body.len()
        );
        s.write_all(head.as_bytes()).map_err(err)?;
        s.write_all(body).map_err(err)?;
        let mut resp = Vec::new();
        s.read_to_end(&mut resp).map_err(err)?;
        let split = resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| ProcessorError("HTTP response without headers".to_owned()))?;
        let status = std::str::from_utf8(&resp[..split])
            .ok()
            .and_then(|h| h.split(' ').nth(1))
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| ProcessorError("HTTP response without a status".to_owned()))?;
        Ok((status, resp[split + 4..].to_vec()))
    }
}

/// Percent-encodes one path segment.
pub(crate) fn encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648() {
        for (i, o) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("admin:", "YWRtaW46"),
        ] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn urls() {
        let s = Server::new("http://localhost:8080", "a", "").unwrap();
        assert_eq!((s.host.as_str(), s.port), ("localhost", 8080));
        assert!(Server::new("https://x", "a", "").is_err());
        assert_eq!(encode_segment("a b/ü.xml"), "a%20b%2F%C3%BC.xml");
    }
}
