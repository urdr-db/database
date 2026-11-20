//! Ratatoskr over WebSocket (spec/protocol §1 "WebSocket", decision 60):
//! the HTTP upgrade on the Ratatoskr port, one frame per binary message,
//! and login without channel binding.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use urdr_engine::Engine;
use urdr_protocol::{Frame, HANDSHAKE_MAX_FRAME_SIZE, Message, v1};
use urdr_security::access::AccessControl;
use urdr_security::scram::{ChannelBinding, ScramClient, ScramCredential};
use urdr_server::{Limits, Server, Shared, tls, websocket};

const PASSWORD: &str = "correct horse battery";

/// The server's frame limit in these tests, kept small so that frames
/// over it are cheap to send.
const MAX_FRAME: u32 = 128 << 10;

struct TestServer {
    addr: SocketAddr,
    cert: CertificateDer<'static>,
    _dir: tempfile::TempDir,
}

async fn start() -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let (cert_pem, key_pem) = tls::generate_self_signed(&["localhost".into()]).unwrap();
    let cert_path = dir.path().join("c.pem");
    let key_path = dir.path().join("k.pem");
    std::fs::write(&cert_path, &cert_pem).unwrap();
    std::fs::write(&key_path, &key_pem).unwrap();
    let config = tls::server_config(&cert_path, &key_path).unwrap();
    let users = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let shared = Shared {
        backend: Arc::new(Engine::open(dir.path().join("db"), users.clone()).unwrap()),
        users,
        login_secret: vec![1; 32],
        limits: Limits {
            max_frame_size: MAX_FRAME,
            ..Limits::default()
        },
        http: None,
    };
    let server = Server::bind("127.0.0.1:0".parse().unwrap(), config, shared)
        .await
        .unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.run());
    TestServer {
        addr,
        cert: CertificateDer::from_pem_slice(cert_pem.as_bytes()).unwrap(),
        _dir: dir,
    }
}

/// A TLS connection offering `alpn` (none if empty).
async fn tls(server: &TestServer, alpn: &[&[u8]]) -> TlsStream<TcpStream> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(server.cert.clone()).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    let tcp = TcpStream::connect(server.addr).await.unwrap();
    TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap()
}

/// Sends a raw HTTP request; returns the status line of the answer.
async fn http(server: &TestServer, alpn: &[&[u8]], request: &str) -> String {
    let mut stream = tls(server, alpn).await;
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut answer))
        .await
        .expect("server answers within 10 s")
        .unwrap();
    let answer = String::from_utf8(answer).unwrap();
    answer.lines().next().unwrap_or_default().to_owned()
}

type Ws = WebSocketStream<TlsStream<TcpStream>>;

async fn connect(server: &TestServer, alpn: &[&[u8]]) -> Ws {
    let stream = tls(server, alpn).await;
    let mut request = "wss://localhost/ratatoskr".into_client_request().unwrap();
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        websocket::SUBPROTOCOL.parse().unwrap(),
    );
    let (ws, response) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    assert_eq!(
        response.headers()["Sec-WebSocket-Protocol"],
        websocket::SUBPROTOCOL
    );
    ws
}

async fn send(ws: &mut Ws, request_id: u32, message: Message) {
    let bytes = Frame::new(request_id, message).to_bytes(MAX_FRAME).unwrap();
    ws.send(WsMessage::Binary(bytes.into())).await.unwrap();
}

/// The next frame, which must fill its message; `None` once the server
/// closed the WebSocket.
async fn recv(ws: &mut Ws) -> Option<Frame> {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("server answers within 10 s");
        match next {
            Some(Ok(WsMessage::Binary(bytes))) => {
                let (frame, used) = Frame::decode(&bytes, MAX_FRAME).unwrap().unwrap();
                assert_eq!(used, bytes.len(), "one frame per message");
                return Some(frame);
            }
            Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
            Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => return None,
            Some(Ok(other)) => panic!("unexpected message {other:?}"),
        }
    }
}

fn hello() -> Message {
    Message::Hello(v1::Hello {
        versions: vec![v1::ProtocolVersion { major: 1, minor: 0 }],
        client_name: "test".into(),
        client_version: "0".into(),
        max_frame_size: 0,
    })
}

/// Expects a fatal error with `code`, then `Goodbye` and the close.
async fn expect_fatal(ws: &mut Ws, code: &str) {
    match recv(ws).await.unwrap().message {
        Message::Error(e) => {
            assert_eq!(format!("{}:{}", e.prefix, e.local_name), code, "{e:?}");
            assert!(e.fatal);
        }
        other => panic!("expected Error, got {other:?}"),
    }
    assert!(matches!(
        recv(ws).await.unwrap().message,
        Message::Goodbye(_)
    ));
    assert!(recv(ws).await.is_none(), "connection closed");
}

#[tokio::test]
async fn a_session_over_websocket() {
    let server = start().await;
    // Browsers offer `http/1.1`; a client may offer no ALPN at all.
    for alpn in [&[tls::ALPN_HTTP][..], &[]] {
        let mut ws = connect(&server, alpn).await;
        send(&mut ws, 0, hello()).await;
        let Message::Welcome(welcome) = recv(&mut ws).await.unwrap().message else {
            panic!("expected Welcome");
        };
        // No TLS keying material reaches a browser, so no channel binding.
        assert_eq!(welcome.auth_mechanisms, ["SCRAM-SHA-256"]);

        let (scram, first) = ScramClient::start("admin", PASSWORD, ChannelBinding::None).unwrap();
        send(
            &mut ws,
            0,
            Message::AuthStart(v1::AuthStart {
                mechanism: scram.mechanism().into(),
                initial_response: first,
            }),
        )
        .await;
        let Message::AuthChallenge(challenge) = recv(&mut ws).await.unwrap().message else {
            panic!("expected AuthChallenge");
        };
        let (verifier, last) = scram.respond(&challenge.data).unwrap();
        send(
            &mut ws,
            0,
            Message::AuthResponse(v1::AuthResponse { data: last }),
        )
        .await;
        let Message::Ready(ready) = recv(&mut ws).await.unwrap().message else {
            panic!("expected Ready");
        };
        verifier.verify(&ready.final_data).unwrap();

        // Pings are the transport's business.
        ws.send(WsMessage::Ping(vec![1, 2].into())).await.unwrap();
        send(
            &mut ws,
            7,
            Message::Execute(v1::Execute {
                query: "'over', 'websocket'".into(),
                ..Default::default()
            }),
        )
        .await;
        let mut items = Vec::new();
        loop {
            let frame = recv(&mut ws).await.unwrap();
            assert_eq!(frame.request_id, 7);
            match frame.message {
                Message::ResultChunk(chunk) => items.extend(chunk.items),
                Message::ResultEnd(end) => {
                    assert_eq!(end.item_count, 2);
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(items[0].data, b"over");
        assert_eq!(items[1].data, b"websocket");

        send(
            &mut ws,
            0,
            Message::Goodbye(v1::Goodbye {
                reason: v1::GoodbyeReason::Normal as i32,
                message: String::new(),
            }),
        )
        .await;
        while recv(&mut ws).await.is_some() {}
    }
}

#[tokio::test]
async fn a_message_must_be_exactly_one_frame() {
    let server = start().await;
    let frame = Frame::new(0, hello()).to_bytes(MAX_FRAME).unwrap();

    let mut ws = connect(&server, &[tls::ALPN_HTTP]).await;
    ws.send(WsMessage::Text("hello".into())).await.unwrap();
    expect_fatal(&mut ws, "urdr:PROT0002").await;

    let mut ws = connect(&server, &[tls::ALPN_HTTP]).await;
    ws.send(WsMessage::Binary(frame[..frame.len() - 1].to_vec().into()))
        .await
        .unwrap();
    expect_fatal(&mut ws, "urdr:PROT0002").await;

    let mut ws = connect(&server, &[tls::ALPN_HTTP]).await;
    let two = [&frame[..], &frame[..]].concat();
    ws.send(WsMessage::Binary(two.into())).await.unwrap();
    expect_fatal(&mut ws, "urdr:PROT0002").await;

    let mut ws = connect(&server, &[tls::ALPN_HTTP]).await;
    ws.send(WsMessage::Binary(vec![].into())).await.unwrap();
    expect_fatal(&mut ws, "urdr:PROT0002").await;
}

#[tokio::test]
async fn frame_size_limits_apply_to_the_frame_in_the_message() {
    let server = start().await;
    // Over the handshake limit, and over the server's limit, which the
    // WebSocket layer refuses before reading it all.
    for payload in [HANDSHAKE_MAX_FRAME_SIZE + 1, 2 * MAX_FRAME] {
        let mut ws = connect(&server, &[tls::ALPN_HTTP]).await;
        let mut message = (payload + 6).to_be_bytes().to_vec();
        message.extend_from_slice(&[1, 0, 0, 0, 0, 0]);
        message.resize(message.len() + payload as usize, 0);
        ws.send(WsMessage::Binary(message.into())).await.unwrap();
        expect_fatal(&mut ws, "urdr:PROT0004").await;
    }
}

#[tokio::test]
async fn other_http_requests_are_refused() {
    let server = start().await;
    let upgrade = "Host: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                   Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    let http11: &[&[u8]] = &[tls::ALPN_HTTP];
    for (request, status) in [
        (
            "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n".to_owned(),
            "HTTP/1.1 404 Not Found",
        ),
        (
            "GET /ratatoskr HTTP/1.1\r\nHost: localhost\r\n\r\n".to_owned(),
            "HTTP/1.1 426 Upgrade Required",
        ),
        // No subprotocol, or another one.
        (
            format!("GET /ratatoskr HTTP/1.1\r\n{upgrade}\r\n"),
            "HTTP/1.1 426 Upgrade Required",
        ),
        (
            format!("GET /ratatoskr HTTP/1.1\r\n{upgrade}Sec-WebSocket-Protocol: chat\r\n\r\n"),
            "HTTP/1.1 426 Upgrade Required",
        ),
        (
            format!(
                "POST /ratatoskr HTTP/1.1\r\n{upgrade}Sec-WebSocket-Protocol: ratatoskr.v1\r\n\r\n"
            ),
            "HTTP/1.1 405 Method Not Allowed",
        ),
        (
            "not http at all\r\n\r\n".to_owned(),
            "HTTP/1.1 400 Bad Request",
        ),
    ] {
        assert_eq!(http(&server, http11, &request).await, status, "{request}");
    }
    // A raw Ratatoskr client that forgot the ALPN id gets HTTP.
    let hello = Frame::new(0, hello()).to_bytes(MAX_FRAME).unwrap();
    let mut stream = tls(&server, &[]).await;
    stream.write_all(&hello).await.unwrap();
    stream.flush().await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 400 "), "{answer:?}");
}

#[tokio::test]
async fn the_server_never_selects_h2() {
    let server = start().await;
    let stream = tls(&server, &[b"h2", tls::ALPN_HTTP]).await;
    assert_eq!(stream.get_ref().1.alpn_protocol(), Some(tls::ALPN_HTTP));
}
