//! WebSocket transport for browsers (spec/protocol §1 "WebSocket",
//! decision 60).
//!
//! A TLS connection that did not choose the `ratatoskr/1` ALPN id speaks
//! HTTP/1.1. [`serve`] reads one request head: `GET /ratatoskr` with a
//! WebSocket upgrade for subprotocol `ratatoskr.v1`, from a page of an
//! allowed origin ([`crate::web`]), is answered with `101` and becomes a
//! Ratatoskr session. A request for Studio's files is answered and the
//! connection waits for the next request. Other paths go to the HTTP API;
//! anything else gets a short error response and the connection closes.
//!
//! After the upgrade each binary message carries exactly one frame,
//! length prefix included. [`WsRead`] checks that and hands the bytes to
//! the same frame reader as TCP, so a malformed message ends the session
//! with `urdr:PROT0002`. [`WsWrite`] cuts the writer's byte stream back
//! into frames and sends each as one binary message.

use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, ready};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::error::{CapacityError, Error as WsError};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Bytes, Message};
use urdr_protocol::HANDSHAKE_MAX_FRAME_SIZE;
use urdr_security::scram::ChannelBinding;

use crate::backend::Backend;
use crate::connection::{self, Shared};
use crate::web::{Studio, Web, is_studio_path};
use urdr_http_api::Pages;

/// The path of the WebSocket endpoint.
pub const PATH: &str = "/ratatoskr";

/// The WebSocket subprotocol of Ratatoskr 1.
pub const SUBPROTOCOL: &str = "ratatoskr.v1";

/// Longest request head the server reads, in bytes.
const MAX_HEAD: usize = 8 << 10;

/// Most headers a request head may have.
const MAX_HEADERS: usize = 64;

/// Bytes of a frame before its payload: length prefix and header.
const FRAME_OVERHEAD: usize = 4 + 6;

/// Most bytes a WebSocket client may send before it has logged in: room
/// for the three handshake frames at the 64 KiB limit and their
/// WebSocket framing, and a little more. The WebSocket layer buffers a
/// whole message before the frame reader sees its length, so without this
/// a client that has not logged in could make the server hold a message
/// as large as the limit after login (security report L1).
const PRE_LOGIN_BYTES: usize = 4 * (HANDSHAKE_MAX_FRAME_SIZE as usize + 64);

/// Serves one HTTP/1.1 connection from `peer`: Studio's files, if the
/// server has them, then the WebSocket upgrade and the Ratatoskr session
/// over it, or the HTTP API.
pub(crate) async fn serve<S, B>(mut stream: S, peer: IpAddr, shared: Arc<Shared<B>>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    B: Backend,
{
    let http = shared.http.is_some();
    let mut read = Vec::new();
    let rest = loop {
        let request = upgrade(&mut stream, read, &shared.web, http);
        match tokio::time::timeout(shared.limits.handshake_timeout, request).await {
            Ok(Ok(Outcome::WebSocket(rest))) => break rest,
            // A Studio file; the connection stays open for the next
            // request, which may be the upgrade.
            Ok(Ok(Outcome::Served(rest))) => read = rest,
            Ok(Ok(Outcome::Http(read))) => {
                // Anything but the WebSocket path is the HTTP API (decision
                // 75), which reads the request again from the start.
                if let Some(http) = &shared.http {
                    let studio = shared.web.studio.clone().map(|s| s as Arc<dyn Pages>);
                    http.serve(Rewind::new(read, stream), Some(peer), studio)
                        .await;
                }
                return;
            }
            _ => {
                let _ = stream.shutdown().await;
                return;
            }
        }
    };
    // The frame limit is checked by the frame reader, which answers with
    // `urdr:PROT0004`; the WebSocket limit only stops anything larger
    // from being buffered first.
    let limit = shared.limits.max_frame_size as usize + FRAME_OVERHEAD;
    let config = WebSocketConfig::default()
        .max_message_size(Some(limit))
        .max_frame_size(Some(limit));
    let logged_in = Arc::new(AtomicBool::new(false));
    let stream = Capped {
        inner: stream,
        read: rest.len(),
        logged_in: Arc::clone(&logged_in),
    };
    let ws = WebSocketStream::from_partially_read(stream, rest, Role::Server, Some(config)).await;
    let (sink, stream) = ws.split();
    let reader = WsRead {
        inner: stream,
        pending: Bytes::new(),
        done: false,
    };
    let writer = WsWrite {
        inner: sink,
        buf: Vec::new(),
    };
    // A browser cannot reach TLS keying material, so there is no channel
    // binding and the server offers plain `SCRAM-SHA-256`.
    let Some((reader, writer)) = connection::serve_halves(
        reader,
        writer,
        ChannelBinding::None,
        Some(peer),
        shared,
        Some(logged_in),
    )
    .await
    else {
        return;
    };
    // Linger on the TLS stream itself: after a refused message the
    // WebSocket layer cannot read on.
    if let Ok(mut ws) = reader.inner.reunite(writer.inner) {
        connection::linger(&mut ws.get_mut().inner).await;
    }
}

/// How a connection's request is answered.
enum Outcome {
    /// Upgraded to WebSocket; the bytes read past the request head.
    WebSocket(Vec<u8>),
    /// Answered with a Studio file, keeping the connection open; the bytes
    /// read past the request head.
    Served(Vec<u8>),
    /// For the HTTP API; everything read so far.
    Http(Vec<u8>),
    /// Answered with an error, or closed.
    Closed,
}

/// What a request head asks for.
enum Head {
    /// A valid upgrade, with its `Sec-WebSocket-Key`.
    Upgrade(String),
    /// Another path, for the HTTP API.
    Http,
    /// A request for Studio: the whole answer, and whether the connection
    /// stays open after it.
    Studio(Vec<u8>, bool),
    /// Anything else: the status line and extra headers of the answer.
    Refuse(&'static str, &'static str),
}

const UPGRADE_REQUIRED: Head = Head::Refuse(
    "426 Upgrade Required",
    "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n",
);

/// Reads a request head, after the bytes already `read`, and answers it,
/// unless it is for the HTTP API (`http`, if the server has one).
async fn upgrade<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    read: Vec<u8>,
    web: &Web,
    http: bool,
) -> io::Result<Outcome> {
    let mut buf = read;
    buf.reserve(1024);
    let (head, used) = loop {
        if !buf.is_empty() {
            let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
            let mut request = httparse::Request::new(&mut headers);
            match request.parse(&buf) {
                Ok(httparse::Status::Complete(used)) => {
                    break (check(&request, web, http), used);
                }
                Ok(httparse::Status::Partial) if buf.len() < MAX_HEAD => {}
                // The HTTP API has its own limits and answers.
                Ok(httparse::Status::Partial) | Err(_) if http && !is_own_path(&buf, web) => {
                    break (Head::Http, 0);
                }
                Ok(httparse::Status::Partial) | Err(httparse::Error::TooManyHeaders) => {
                    break (Head::Refuse("431 Request Header Fields Too Large", ""), 0);
                }
                Err(_) => break (Head::Refuse("400 Bad Request", ""), 0),
            }
        }
        let mut chunk = [0u8; 1024];
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(Outcome::Closed);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    match head {
        Head::Upgrade(key) => {
            let response = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {}\r\n\
                 Sec-WebSocket-Protocol: {SUBPROTOCOL}\r\n\r\n",
                derive_accept_key(key.as_bytes())
            );
            stream.write_all(response.as_bytes()).await?;
            stream.flush().await?;
            Ok(Outcome::WebSocket(buf.split_off(used)))
        }
        Head::Http => Ok(Outcome::Http(buf)),
        Head::Studio(answer, open) => {
            stream.write_all(&answer).await?;
            stream.flush().await?;
            Ok(if open {
                Outcome::Served(buf.split_off(used))
            } else {
                Outcome::Closed
            })
        }
        Head::Refuse(status, headers) => {
            let response = format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).await?;
            stream.flush().await?;
            Ok(Outcome::Closed)
        }
    }
}

/// Whether the request line in `buf`, as far as it has arrived, asks for
/// the WebSocket path or, if the server serves Studio, a Studio path.
fn is_own_path(buf: &[u8], web: &Web) -> bool {
    let line = buf.split(|&b| b == b'\n').next().unwrap_or_default();
    let target = line.split(|&b| b == b' ').nth(1).unwrap_or_default();
    let path = target.split(|&b| b == b'?').next().unwrap_or_default();
    path == PATH.as_bytes() || web.studio.is_some() && is_studio_path(path)
}

/// Decides how to answer a complete request head.
fn check(request: &httparse::Request<'_, '_>, web: &Web, http: bool) -> Head {
    let path = request.path.unwrap_or_default();
    let path = path.split_once('?').map_or(path, |(p, _)| p);
    if let Some(studio) = web.studio.as_deref()
        && is_studio_path(path.as_bytes())
    {
        return studio_answer(request, studio, path);
    }
    if path != PATH {
        return if http {
            Head::Http
        } else {
            Head::Refuse("404 Not Found", "")
        };
    }
    if request.method != Some("GET") {
        return Head::Refuse("405 Method Not Allowed", "Allow: GET\r\n");
    }
    // All values of a header, split at commas and trimmed.
    let tokens = |name: &str| {
        request
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name))
            .filter_map(|h| std::str::from_utf8(h.value).ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .collect::<Vec<_>>()
    };
    let has = |name: &str, token: &str| tokens(name).iter().any(|t| t.eq_ignore_ascii_case(token));
    let upgrade = request.version == Some(1)
        && has("Upgrade", "websocket")
        && has("Connection", "upgrade")
        && has("Sec-WebSocket-Version", "13")
        && tokens("Sec-WebSocket-Protocol").contains(&SUBPROTOCOL);
    let key = match tokens("Sec-WebSocket-Key").as_slice() {
        [key] if upgrade && !key.is_empty() => (*key).to_owned(),
        _ => return UPGRADE_REQUIRED,
    };
    // A browser always sends `Origin`; other clients need not.
    let values = |name: &str| {
        request
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| std::str::from_utf8(h.value).ok())
            .collect::<Vec<_>>()
    };
    let host = match values("Host").as_slice() {
        [Some(h)] => Some(h.trim()),
        _ => None,
    };
    match values("Origin").as_slice() {
        [] => Head::Upgrade(key),
        [Some(origin)] if web.origin_allowed(origin.trim(), host) => Head::Upgrade(key),
        _ => FORBIDDEN,
    }
}

const FORBIDDEN: Head = Head::Refuse("403 Forbidden", "");

/// The answer to a request for one of Studio's files.
fn studio_answer(request: &httparse::Request<'_, '_>, studio: &Studio, path: &str) -> Head {
    let method = request.method.unwrap_or_default();
    let header = |name: &str| {
        request
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name))
            .filter_map(|h| std::str::from_utf8(h.value).ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .collect::<Vec<_>>()
    };
    // These requests have no body; one that says otherwise would leave
    // bytes on the connection that are not the next request.
    if matches!(method, "GET" | "HEAD")
        && (!header("Transfer-Encoding").is_empty()
            || header("Content-Length").iter().any(|v| *v != "0"))
    {
        return Head::Refuse("400 Bad Request", "");
    }
    let Some(page) = studio.page(method, path) else {
        return Head::Refuse("404 Not Found", "");
    };
    if page.status == 405 {
        return Head::Refuse("405 Method Not Allowed", "Allow: GET, HEAD\r\n");
    }
    let close = request.version != Some(1)
        || header("Connection")
            .iter()
            .any(|t| t.eq_ignore_ascii_case("close"));
    let mut answer = format!("HTTP/1.1 {} {}\r\n", page.status, page.reason());
    for (name, value) in &page.headers {
        answer.push_str(&format!("{name}: {value}\r\n"));
    }
    answer.push_str(&format!("Content-Length: {}\r\n", page.length));
    if close {
        answer.push_str("Connection: close\r\n");
    }
    answer.push_str("\r\n");
    let mut answer = answer.into_bytes();
    answer.extend_from_slice(&page.body);
    Head::Studio(answer, !close)
}

/// A stream that first gives back bytes already read from it.
struct Rewind<S> {
    read: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S> Rewind<S> {
    fn new(read: Vec<u8>, inner: S) -> Self {
        Self { read, at: 0, inner }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Rewind<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.at < self.read.len() {
            let n = buf.remaining().min(self.read.len() - self.at);
            let at = self.at;
            buf.put_slice(&self.read[at..at + n]);
            self.at += n;
            if self.at == self.read.len() {
                self.read = Vec::new();
                self.at = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Rewind<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn malformed(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// The length of the first frame in `buf`, prefix included, if all of
/// it is there.
fn whole_frame(buf: &[u8]) -> Option<usize> {
    let prefix: [u8; 4] = buf.get(..4)?.try_into().ok()?;
    let total = 4 + u32::from_be_bytes(prefix) as usize;
    (buf.len() >= total).then_some(total)
}

/// The client's messages as one byte stream of frames.
struct WsRead<S> {
    inner: SplitStream<WebSocketStream<S>>,
    /// The rest of the current message.
    pending: Bytes,
    /// The client closed the WebSocket.
    done: bool,
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for WsRead<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        loop {
            if !this.pending.is_empty() {
                let n = this.pending.len().min(buf.remaining());
                buf.put_slice(&this.pending.split_to(n));
                return Poll::Ready(Ok(()));
            }
            if this.done {
                return Poll::Ready(Ok(()));
            }
            match ready!(this.inner.poll_next_unpin(cx)) {
                None | Some(Ok(Message::Close(_))) => this.done = true,
                Some(Ok(Message::Binary(message))) => {
                    if whole_frame(&message) != Some(message.len()) {
                        return Poll::Ready(Err(malformed(
                            "a WebSocket message must hold exactly one frame",
                        )));
                    }
                    this.pending = message;
                }
                Some(Ok(Message::Text(_))) => {
                    return Poll::Ready(Err(malformed("text WebSocket message")));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Err(WsError::Io(e))) if is_pre_login_limit(&e) => {
                    // More than the handshake frames may hold: refused
                    // like a frame over the handshake limit, whose length
                    // counts the 6-byte header too.
                    let length = HANDSHAKE_MAX_FRAME_SIZE + 6 + 1;
                    this.pending = Bytes::copy_from_slice(&length.to_be_bytes());
                }
                Some(Err(WsError::Capacity(CapacityError::MessageTooLong { size, .. }))) => {
                    // Too large to buffer: hand on a length prefix of that
                    // size, which the frame reader refuses with
                    // `urdr:PROT0004` as it would on TCP.
                    let length = u32::try_from(size.saturating_sub(4)).unwrap_or(u32::MAX);
                    this.pending = Bytes::copy_from_slice(&length.to_be_bytes());
                }
                Some(Err(e)) => return Poll::Ready(Err(io::Error::other(e))),
            }
        }
    }
}

/// The connection under the WebSocket layer, which refuses to read more
/// than [`PRE_LOGIN_BYTES`] until `logged_in` is set.
struct Capped<S> {
    inner: S,
    /// Bytes read so far, until login.
    read: usize,
    logged_in: Arc<AtomicBool>,
}

/// The read error [`Capped`] gives.
#[derive(Debug)]
struct PreLoginLimit;

impl std::fmt::Display for PreLoginLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "more than {PRE_LOGIN_BYTES} bytes before login")
    }
}

impl std::error::Error for PreLoginLimit {}

fn is_pre_login_limit(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<PreLoginLimit>())
}

impl<S: AsyncRead + Unpin> AsyncRead for Capped<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.logged_in.load(Ordering::Acquire) {
            return Pin::new(&mut this.inner).poll_read(cx, buf);
        }
        let left = PRE_LOGIN_BYTES.saturating_sub(this.read);
        if left == 0 {
            return Poll::Ready(Err(io::Error::other(PreLoginLimit)));
        }
        // Read no more than is left into the start of the free space.
        let room = buf.initialize_unfilled_to(left.min(buf.remaining()));
        let mut part = ReadBuf::new(room);
        ready!(Pin::new(&mut this.inner).poll_read(cx, &mut part))?;
        let n = part.filled().len();
        buf.advance(n);
        this.read += n;
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Capped<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Sends the writer's frames, one binary message each.
struct WsWrite<S> {
    inner: SplitSink<WebSocketStream<S>, Message>,
    /// Bytes written but not yet sent; at most one frame in practice,
    /// since the connection writes whole frames.
    buf: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> WsWrite<S> {
    /// Hands every whole frame in the buffer to the WebSocket.
    fn poll_send_frames(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while let Some(total) = whole_frame(&self.buf) {
            ready!(self.inner.poll_ready_unpin(cx)).map_err(io::Error::other)?;
            let rest = self.buf.split_off(total);
            let frame = std::mem::replace(&mut self.buf, rest);
            self.inner
                .start_send_unpin(Message::Binary(frame.into()))
                .map_err(io::Error::other)?;
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for WsWrite<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        ready!(self.poll_send_frames(cx))?;
        self.buf.extend_from_slice(data);
        Poll::Ready(Ok(data.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_send_frames(cx))?;
        self.inner.poll_flush_unpin(cx).map_err(io::Error::other)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.as_mut().poll_flush(cx))?;
        self.inner.poll_close_unpin(cx).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_frames() {
        assert_eq!(whole_frame(&[]), None);
        assert_eq!(whole_frame(&[0, 0, 0]), None);
        assert_eq!(whole_frame(&[0, 0, 0, 2, 9]), None);
        assert_eq!(whole_frame(&[0, 0, 0, 2, 9, 9]), Some(6));
        assert_eq!(whole_frame(&[0, 0, 0, 2, 9, 9, 1]), Some(6));
    }
}
