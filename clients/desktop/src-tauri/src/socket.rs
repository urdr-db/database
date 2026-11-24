//! Connections to Urdr servers, opened by the app's native code rather than
//! by the web view.
//!
//! A web page's WebSocket carries the page's origin, which a server refuses
//! unless it lists it with `--allow-origin`. A connection opened here sends
//! no `Origin` header, as `urdr shell` and the other clients do, so the app
//! reaches any server unchanged. TLS is checked by [`crate::trust`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
use serde::Serialize;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Message};

use crate::trust::{Pins, Verifier};

/// An open WebSocket to a server.
pub type Socket = WebSocketStream<TlsStream<TcpStream>>;

/// Largest message the app takes from a server: the TypeScript client's
/// largest frame (16 MiB) and some room.
const MAX_MESSAGE: usize = 17 << 20;

/// Why a connection could not be opened.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConnectError {
    /// The server's certificate is not trusted: the system does not vouch
    /// for it and the user has not accepted it for this server.
    #[serde(rename_all = "camelCase")]
    Untrusted {
        server: String,
        fingerprint: String,
        /// The user had accepted another certificate for this server.
        changed: bool,
        reason: String,
    },
    /// Anything else: a bad address, no answer, a refused upgrade.
    Failed { message: String },
}

impl ConnectError {
    fn failed(message: impl std::fmt::Display) -> Self {
        ConnectError::Failed {
            message: message.to_string(),
        }
    }
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Untrusted { server, reason, .. } => {
                write!(f, "the certificate of {server} is not trusted: {reason}")
            }
            ConnectError::Failed { message } => f.write_str(message),
        }
    }
}

/// What the app needs to check servers' certificates.
pub struct Tls {
    pub provider: Arc<CryptoProvider>,
    pub roots: Option<Arc<WebPkiServerVerifier>>,
    pub pins: Pins,
}

/// The `host:port` a `wss://` URL names, as pins are kept.
pub fn server_of(url: &str) -> Result<(String, String, u16), ConnectError> {
    let request = url.into_client_request().map_err(ConnectError::failed)?;
    let uri = request.uri();
    if uri.scheme_str() != Some("wss") {
        return Err(ConnectError::failed(format!(
            "{url} is not a wss:// address; Urdr servers always use TLS"
        )));
    }
    let host = uri
        .host()
        .ok_or_else(|| ConnectError::failed(format!("{url} names no host")))?;
    let port = uri.port_u16().unwrap_or(443);
    let bare = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    Ok((format!("{host}:{port}"), bare, port))
}

/// Opens a WebSocket to `url` asking for `protocol`, and returns it with
/// the subprotocol the server chose.
pub async fn connect(
    url: &str,
    protocol: &str,
    tls: &Tls,
) -> Result<(Socket, String), ConnectError> {
    let (server, host, port) = server_of(url)?;
    let mut request = url.into_client_request().map_err(ConnectError::failed)?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(protocol).map_err(ConnectError::failed)?,
    );

    let pinned = tls.pins.get(&server);
    let verifier = Verifier::new(tls.roots.clone(), pinned.clone(), Arc::clone(&tls.provider));
    let refused = verifier.refused();
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::clone(&tls.provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(ConnectError::failed)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    // HTTP/1.1, which carries the WebSocket upgrade (spec/protocol §1).
    config.alpn_protocols = vec![b"http/1.1".to_vec()];

    let name = ServerName::try_from(host.clone()).map_err(ConnectError::failed)?;
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| ConnectError::failed(format!("cannot reach {server}: {e}")))?;
    let _ = tcp.set_nodelay(true);
    let stream = match TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
    {
        Ok(s) => s,
        Err(e) => {
            let seen = refused.lock().unwrap_or_else(|p| p.into_inner()).take();
            return Err(match seen {
                Some(r) => ConnectError::Untrusted {
                    server,
                    changed: pinned.is_some_and(|p| p != r.fingerprint),
                    fingerprint: r.fingerprint,
                    reason: r.reason,
                },
                None => ConnectError::failed(format!("TLS with {server} failed: {e}")),
            });
        }
    };
    let mut ws = WebSocketConfig::default();
    ws.max_message_size = Some(MAX_MESSAGE);
    ws.max_frame_size = Some(MAX_MESSAGE);
    let (socket, response) = tokio_tungstenite::client_async_with_config(request, stream, Some(ws))
        .await
        .map_err(|e| ConnectError::failed(format!("WebSocket to {url} refused: {e}")))?;
    let chosen = response
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    Ok((socket, chosen))
}

/// What the app tells the page about an open socket.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum SocketEvent {
    Closed { code: u16, reason: String },
    Error { message: String },
}

enum Out {
    Data(Vec<u8>),
    Close,
}

/// The open sockets, by the number the page knows them by.
#[derive(Default)]
pub struct Sockets {
    next: AtomicU32,
    open: Mutex<HashMap<u32, mpsc::UnboundedSender<Out>>>,
}

impl Sockets {
    /// Starts moving messages between `socket` and the page: each binary
    /// message to `on_data`, its end to `on_event`. Returns its number.
    pub fn start(
        self: &Arc<Self>,
        socket: Socket,
        on_data: impl Fn(Vec<u8>) + Send + 'static,
        on_event: impl Fn(SocketEvent) + Send + 'static,
    ) -> u32 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.lock().insert(id, tx);
        let (mut sink, mut stream) = socket.split();
        tauri::async_runtime::spawn(async move {
            while let Some(out) = rx.recv().await {
                let sent = match out {
                    Out::Data(bytes) => sink.send(Message::Binary(Bytes::from(bytes))).await,
                    Out::Close => {
                        let _ = sink.close().await;
                        break;
                    }
                };
                if sent.is_err() {
                    break;
                }
            }
        });
        let sockets = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let end = loop {
                match stream.next().await {
                    Some(Ok(Message::Binary(bytes))) => on_data(bytes.to_vec()),
                    Some(Ok(Message::Close(frame))) => {
                        break frame.map_or((1005, String::new()), |f| {
                            (f.code.into(), f.reason.to_string())
                        });
                    }
                    // The server sends binary messages only.
                    Some(Ok(Message::Text(_))) => {
                        on_event(SocketEvent::Error {
                            message: "unexpected text message from the server".into(),
                        });
                        break (1002, String::new());
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        on_event(SocketEvent::Error {
                            message: e.to_string(),
                        });
                        break (1006, String::new());
                    }
                    None => break (1006, String::new()),
                }
            };
            if let Some(tx) = sockets.lock().remove(&id) {
                let _ = tx.send(Out::Close);
            }
            on_event(SocketEvent::Closed {
                code: end.0,
                reason: end.1,
            });
        });
        id
    }

    /// Sends one binary message.
    pub fn send(&self, id: u32, bytes: Vec<u8>) -> Result<(), String> {
        self.lock()
            .get(&id)
            .ok_or_else(|| "the connection is closed".to_string())?
            .send(Out::Data(bytes))
            .map_err(|_| "the connection is closed".to_string())
    }

    /// Closes a socket; its end still reaches `on_event`.
    pub fn close(&self, id: u32) {
        if let Some(tx) = self.lock().get(&id) {
            let _ = tx.send(Out::Close);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u32, mpsc::UnboundedSender<Out>>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
// tungstenite's handshake callback returns its large error type.
#[allow(clippy::result_large_err)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    #[test]
    fn servers_are_host_and_port() {
        assert_eq!(
            server_of("wss://db.example.org:7878/ratatoskr").unwrap().0,
            "db.example.org:7878"
        );
        assert_eq!(
            server_of("wss://db.example.org/x").unwrap().0,
            "db.example.org:443"
        );
        assert_eq!(server_of("wss://[::1]:7878").unwrap().1, "::1");
        assert!(server_of("ws://db.example.org").is_err());
        assert!(server_of("https://db.example.org").is_err());
    }

    /// A server with a self-signed certificate that answers one WebSocket
    /// upgrade, echoes one message, and reports the request's headers.
    async fn server() -> (u16, String, tokio::task::JoinHandle<Option<String>>) {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = CertificateDer::from(cert.cert.der().to_vec());
        let fp = crate::trust::fingerprint(&der);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der], key)
            .unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let mut origin = None;
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                // Refused handshakes end here; the next attempt follows.
                let Ok(tls) = acceptor.accept(tcp).await else {
                    continue;
                };
                let mut ws = tokio_tungstenite::accept_hdr_async(
                    tls,
                    |req: &Request, mut resp: Response| {
                        origin = req
                            .headers()
                            .get("Origin")
                            .map(|v| v.to_str().unwrap().to_string());
                        resp.headers_mut().insert(
                            "Sec-WebSocket-Protocol",
                            HeaderValue::from_static("ratatoskr.v1"),
                        );
                        Ok(resp)
                    },
                )
                .await
                .unwrap();
                if let Some(Ok(m)) = ws.next().await {
                    ws.send(m).await.unwrap();
                }
                let _ = ws.close(None).await;
                return origin;
            }
        });
        (port, fp, task)
    }

    #[tokio::test]
    async fn a_self_signed_server_is_trusted_once_pinned() {
        let (port, fp, task) = server().await;
        let dir = tempfile::tempdir().unwrap();
        let tls = Tls {
            provider: Arc::new(rustls::crypto::ring::default_provider()),
            roots: None,
            pins: Pins::load(Some(dir.path().join("pins.json"))),
        };
        let url = format!("wss://localhost:{port}/ratatoskr");
        let server = format!("localhost:{port}");

        // Unknown: refused, with the fingerprint to show the user.
        match connect(&url, "ratatoskr.v1", &tls).await {
            Err(ConnectError::Untrusted {
                fingerprint,
                changed,
                server: s,
                ..
            }) => {
                assert_eq!(fingerprint, fp);
                assert!(!changed);
                assert_eq!(s, server);
            }
            other => panic!("expected Untrusted, got {:?}", other.map(|_| ())),
        }

        // Another certificate pinned: refused as changed.
        tls.pins.set(&server, "00:11").unwrap();
        match connect(&url, "ratatoskr.v1", &tls).await {
            Err(ConnectError::Untrusted { changed, .. }) => assert!(changed),
            other => panic!("expected Untrusted, got {:?}", other.map(|_| ())),
        }

        // Pinned: connects, with the subprotocol and no Origin header.
        tls.pins.set(&server, &fp).unwrap();
        let (mut socket, chosen) = connect(&url, "ratatoskr.v1", &tls).await.unwrap();
        assert_eq!(chosen, "ratatoskr.v1");
        socket
            .send(Message::Binary(Bytes::from_static(b"\x01\x02")))
            .await
            .unwrap();
        match socket.next().await {
            Some(Ok(Message::Binary(b))) => assert_eq!(&b[..], b"\x01\x02"),
            other => panic!("expected the echo, got {other:?}"),
        }
        assert_eq!(task.await.unwrap(), None, "no Origin header");
    }
}
