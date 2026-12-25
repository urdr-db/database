//! Ratatoskr over WebSocket (spec/protocol §1 "WebSocket", decision 60):
//! the HTTP upgrade on the Ratatoskr port, one frame per binary message,
//! and login without channel binding; the check of a page's origin and
//! Studio's files (work package ST-05).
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
use urdr_http_api::Api;
use urdr_protocol::{Frame, HANDSHAKE_MAX_FRAME_SIZE, Message, v1};
use urdr_security::access::AccessControl;
use urdr_security::scram::{ChannelBinding, ScramClient, ScramCredential};
use urdr_server::web::{Studio, Web};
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
    start_with(Web::default()).await
}

async fn start_with(web: Web) -> TestServer {
    start_full(web, false).await
}

/// A server with `web`, and the HTTP API if `api`.
async fn start_full(web: Web, api: bool) -> TestServer {
    start_framed(web, api, MAX_FRAME).await
}

/// [`start_full`], taking frames up to `max_frame` bytes after login.
async fn start_framed(web: Web, api: bool, max_frame: u32) -> TestServer {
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
    let engine = Engine::open(dir.path().join("db"), users.clone()).unwrap();
    let tokens: Arc<urdr_http_api::Tokens> = Arc::default();
    let http = api.then(|| {
        Api::new(
            engine.clone(),
            users.clone(),
            vec![2; 32],
            1 << 20,
            Arc::clone(&tokens),
        )
        .service()
    });
    let shared = Shared {
        backend: Arc::new(engine),
        users,
        login_secret: vec![1; 32],
        limits: Limits {
            max_frame_size: max_frame,
            ..Limits::default()
        },
        http,
        tokens,
        logins: Default::default(),
        web,
        log: Default::default(),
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
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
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

const UPGRADE: &str = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\
                       Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                       Sec-WebSocket-Protocol: ratatoskr.v1\r\n";

/// Reads one answer from `stream`: its head, and its body unless `head`
/// (the answer to a `HEAD` request).
async fn response(stream: &mut TlsStream<TcpStream>, head: bool) -> (String, Vec<u8>) {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8; 1];
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut byte))
            .await
            .expect("server answers within 10 s")
            .unwrap();
        assert_eq!(n, 1, "connection closed after {bytes:?}");
        bytes.push(byte[0]);
    }
    let text = String::from_utf8(bytes).unwrap();
    let length: usize = text
        .lines()
        .find_map(|l| {
            l.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, n)| n.trim())
        })
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; if head { 0 } else { length }];
    stream.read_exact(&mut body).await.unwrap();
    (text, body)
}

#[tokio::test]
async fn upgrades_from_other_origins_are_refused() {
    let server = start_with(Web {
        origins: vec!["http://localhost:5173".into()],
        studio: None,
    })
    .await;
    let port = server.addr.port();
    let switching = "HTTP/1.1 101 Switching Protocols";
    let forbidden = "HTTP/1.1 403 Forbidden";
    for (headers, status) in [
        // Not a browser: no origin.
        (String::new(), switching),
        // The server's own origin, and one from the configuration.
        (format!("Origin: https://localhost:{port}\r\n"), switching),
        (format!("Origin: HTTPS://LocalHost:{port}\r\n"), switching),
        ("Origin: http://localhost:5173\r\n".to_owned(), switching),
        // Anything else.
        ("Origin: https://evil.example\r\n".to_owned(), forbidden),
        (format!("Origin: http://localhost:{port}\r\n"), forbidden),
        (
            format!("Origin: https://localhost:{}\r\n", port + 1),
            forbidden,
        ),
        ("Origin: http://localhost:5174\r\n".to_owned(), forbidden),
        ("Origin: null\r\n".to_owned(), forbidden),
        (
            format!("Origin: https://localhost:{port}\r\nOrigin: https://evil.example\r\n"),
            forbidden,
        ),
    ] {
        let request =
            format!("GET /ratatoskr HTTP/1.1\r\nHost: localhost:{port}\r\n{UPGRADE}{headers}\r\n");
        let mut stream = tls(&server, &[tls::ALPN_HTTP]).await;
        stream.write_all(request.as_bytes()).await.unwrap();
        let (head, _) = response(&mut stream, false).await;
        assert!(head.starts_with(status), "{headers}: {head}");
    }
    // Without a Host header there is no own origin to match.
    let request =
        format!("GET /ratatoskr HTTP/1.1\r\n{UPGRADE}Origin: https://localhost:{port}\r\n\r\n");
    let mut stream = tls(&server, &[tls::ALPN_HTTP]).await;
    stream.write_all(request.as_bytes()).await.unwrap();
    assert!(response(&mut stream, false).await.0.starts_with(forbidden));
}

#[tokio::test]
async fn studio_files_are_served() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<!doctype html>").unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/app-1.js"), "go()").unwrap();
    let server = start_with(Web {
        origins: Vec::new(),
        studio: Some(Arc::new(Studio::load(dir.path()).unwrap())),
    })
    .await;
    let http11: &[&[u8]] = &[tls::ALPN_HTTP];
    for (request, status) in [
        (
            "GET /studio HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 301 Moved Permanently",
        ),
        (
            "GET /studio/nothing.js HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 404 Not Found",
        ),
        (
            "GET /studio/../index.html HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 404 Not Found",
        ),
        (
            "GET /studio/assets HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 404 Not Found",
        ),
        (
            "POST /studio/ HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 405 Method Not Allowed",
        ),
        (
            "GET /studio/ HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello",
            "HTTP/1.1 400 Bad Request",
        ),
        // HTTP/1.0 closes after the answer.
        ("GET /studio/ HTTP/1.0\r\n\r\n", "HTTP/1.1 200 OK"),
        // Other paths are not Studio's.
        (
            "GET /studiox HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "HTTP/1.1 404 Not Found",
        ),
    ] {
        assert_eq!(http(&server, http11, request).await, status, "{request}");
    }

    // Two requests, sent at once, on one connection; then the upgrade.
    let mut stream = tls(&server, http11).await;
    stream
        .write_all(
            b"GET /studio/ HTTP/1.1\r\nHost: localhost\r\n\r\n\
              HEAD /studio/assets/app-1.js HTTP/1.1\r\nHost: localhost\r\n\r\n",
        )
        .await
        .unwrap();
    let (head, body) = response(&mut stream, false).await;
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(head.contains("Content-Security-Policy: default-src 'self';"));
    assert!(head.contains("X-Content-Type-Options: nosniff\r\n"));
    assert_eq!(body, b"<!doctype html>");
    let (head, _) = response(&mut stream, true).await;
    assert!(head.contains("Content-Type: text/javascript; charset=utf-8\r\n"));
    assert!(head.contains("Content-Length: 4\r\n"));
    assert!(head.contains("Cache-Control: public, max-age=31536000, immutable\r\n"));
    let request = format!(
        "GET /ratatoskr HTTP/1.1\r\nHost: localhost:{0}\r\n{UPGRADE}Origin: https://localhost:{0}\r\n\r\n",
        server.addr.port()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let (head, _) = response(&mut stream, false).await;
    assert!(
        head.starts_with("HTTP/1.1 101 Switching Protocols"),
        "{head}"
    );
}

// A browser sends any request on a connection it keeps open: after the
// HTTP API has answered one, Studio's files are still served on it.
#[tokio::test]
async fn studio_is_served_after_an_api_request() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<!doctype html>").unwrap();
    let server = start_full(
        Web {
            origins: Vec::new(),
            studio: Some(Arc::new(Studio::load(dir.path()).unwrap())),
        },
        true,
    )
    .await;
    let mut stream = tls(&server, &[tls::ALPN_HTTP]).await;
    for path in [
        "/studio/",
        "/.well-known/appspecific/com.chrome.devtools.json",
    ] {
        let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let (head, _) = response(&mut stream, false).await;
        assert!(head.starts_with("HTTP/1.1 "), "{head}");
    }
    let requests = [
        ("GET /studio/ HTTP/1.1", "HTTP/1.1 200 OK"),
        ("HEAD /studio/ HTTP/1.1", "HTTP/1.1 200 OK"),
        ("GET /studio HTTP/1.1", "HTTP/1.1 301 Moved Permanently"),
        ("GET /studio/nothing.js HTTP/1.1", "HTTP/1.1 404 Not Found"),
        ("POST /studio/ HTTP/1.1", "HTTP/1.1 405 Method Not Allowed"),
    ];
    for (line, status) in requests {
        let request = format!("{line}\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let head_request = line.starts_with("HEAD");
        let (head, body) = response(&mut stream, head_request).await;
        assert!(head.starts_with(status), "{line}: {head}");
        if status.ends_with("200 OK") {
            let lower = head.to_ascii_lowercase();
            assert!(
                lower.contains("content-type: text/html; charset=utf-8\r\n"),
                "{head}"
            );
            assert!(lower.contains("content-security-policy: default-src 'self';"));
            assert!(lower.contains("content-length: 15\r\n"), "{head}");
            assert_eq!(
                body,
                if head_request {
                    &b""[..]
                } else {
                    b"<!doctype html>"
                }
            );
        }
    }
    // Other paths are still the API's.
    stream
        .write_all(b"GET /studiox HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let (head, body) = response(&mut stream, false).await;
    assert!(head.starts_with("HTTP/1.1 404 Not Found"), "{head}");
    assert!(String::from_utf8(body).unwrap().contains("urdr:HTTP0003"));
}

#[tokio::test]
async fn without_studio_its_path_is_not_found() {
    let server = start().await;
    let request = "GET /studio/ HTTP/1.1\r\nHost: localhost\r\n\r\n";
    assert_eq!(
        http(&server, &[tls::ALPN_HTTP], request).await,
        "HTTP/1.1 404 Not Found"
    );
}

/// A WebSocket at protocol 1.9 that logged in with `token`.
async fn token_session(server: &TestServer, token: &str) -> Ws {
    let mut ws = connect(server, &[tls::ALPN_HTTP]).await;
    let Message::Hello(mut h) = hello() else {
        unreachable!()
    };
    h.versions[0].minor = 9;
    send(&mut ws, 0, Message::Hello(h)).await;
    let Message::Welcome(welcome) = recv(&mut ws).await.unwrap().message else {
        panic!("expected Welcome");
    };
    assert_eq!(welcome.auth_mechanisms, ["SCRAM-SHA-256", "TOKEN"]);
    send(
        &mut ws,
        0,
        Message::AuthStart(v1::AuthStart {
            mechanism: "TOKEN".into(),
            initial_response: token.as_bytes().to_vec(),
        }),
    )
    .await;
    let answer = recv(&mut ws).await.unwrap().message;
    assert!(matches!(answer, Message::Ready(_)), "{answer:?}");
    ws
}

#[tokio::test]
async fn http_and_websocket_share_login_tokens() {
    let server = start_full(Web::default(), true).await;
    let mut stream = tls(&server, &[tls::ALPN_HTTP]).await;
    // admin:correct horse battery
    let request = "POST /v1/tokens HTTP/1.1\r\nHost: localhost\r\nAuthorization: Basic YWRtaW46Y29ycmVjdCBob3JzZSBiYXR0ZXJ5\r\nContent-Length: 0\r\n\r\n";
    stream.write_all(request.as_bytes()).await.unwrap();
    let (head, body) = response(&mut stream, false).await;
    assert!(head.starts_with("HTTP/1.1 201"), "{head}");
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let from_http = json["token"].as_str().unwrap().to_owned();

    // The HTTP API's token logs in over the WebSocket...
    let mut ws = token_session(&server, &from_http).await;
    send(&mut ws, 1, Message::CreateToken(v1::CreateToken {})).await;
    let Message::Token(from_ws) = recv(&mut ws).await.unwrap().message else {
        panic!("expected Token");
    };
    // ...and a Ratatoskr token is an HTTP bearer token.
    let request = format!(
        "GET /v1/databases HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\n\r\n",
        from_ws.token
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let (head, _) = response(&mut stream, false).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
}

#[tokio::test]
async fn http_api_requests_are_in_the_server_log() {
    let server = start_full(Web::default(), true).await;
    let mut stream = tls(&server, &[tls::ALPN_HTTP]).await;
    // admin:correct horse battery
    let admin = "Authorization: Basic YWRtaW46Y29ycmVjdCBob3JzZSBiYXR0ZXJ5";
    let mut ask = async |request: String| {
        stream.write_all(request.as_bytes()).await.unwrap();
        let (head, body) = response(&mut stream, false).await;
        (head, String::from_utf8(body).unwrap())
    };
    let query = r#"{"query": "1 + 1, 3"}"#;
    let (head, _) = ask(format!(
        "POST /v1/query HTTP/1.1\r\nHost: x\r\n{admin}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{query}",
        query.len()
    ))
    .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let (head, _) = ask(format!(
        "GET /v1/databases/none/documents/c/a.xml HTTP/1.1\r\nHost: x\r\n{admin}\r\n\r\n"
    ))
    .await;
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
    // admin:wrong
    let (head, _) = ask(
        "GET /v1/databases HTTP/1.1\r\nHost: x\r\nAuthorization: Basic YWRtaW46d3Jvbmc=\r\n\r\n"
            .into(),
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 401"), "{head}");
    let (head, _) = ask("GET /v1/health HTTP/1.1\r\nHost: x\r\n\r\n".into()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let (head, body) = ask(format!(
        "POST /v1/tokens HTTP/1.1\r\nHost: x\r\n{admin}\r\nContent-Length: 0\r\n\r\n"
    ))
    .await;
    assert!(head.starts_with("HTTP/1.1 201"), "{head}");
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();

    let mut ws = token_session(&server, json["token"].as_str().unwrap()).await;
    send(
        &mut ws,
        1,
        Message::ReadServerLog(v1::ReadServerLog { after: 0, limit: 0 }),
    )
    .await;
    let mut entries = Vec::new();
    loop {
        match recv(&mut ws).await.unwrap().message {
            Message::ServerLog(l) => entries.extend(l.entries),
            Message::ResourceDone(_) => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    let http: Vec<_> = entries.iter().filter(|e| e.transport == "http").collect();
    let seen: Vec<_> = http
        .iter()
        .map(|e| {
            (
                e.request(),
                e.http_method.as_str(),
                e.http_path.as_str(),
                e.http_status,
                e.outcome(),
                e.user.as_str(),
            )
        })
        .collect();
    use v1::{FrameType as T, ServerLogOutcome as O};
    assert_eq!(
        seen,
        [
            (T::Execute, "POST", "/v1/query", 200, O::Ok, "admin"),
            (
                T::RetrieveDocument,
                "GET",
                "/v1/databases/none/documents/c/a.xml",
                404,
                O::Error,
                "admin"
            ),
            (
                T::ListDatabases,
                "GET",
                "/v1/databases",
                401,
                O::Error,
                "admin"
            ),
            (T::CreateToken, "POST", "/v1/tokens", 201, O::Ok, "admin"),
        ]
    );
    assert_eq!(http[0].query, "1 + 1, 3");
    assert_eq!(http[0].items, 2);
    assert_eq!(http[0].session, "");
    assert_eq!(http[0].address, "127.0.0.1");
    assert_eq!(
        (http[1].database.as_str(), http[1].path.as_str()),
        ("none", "c/a.xml")
    );
    let error = http[1].error.as_ref().unwrap();
    assert_eq!(
        (error.prefix.as_str(), error.local_name.as_str()),
        ("urdr", "RES0001")
    );
    assert_eq!(http[2].error.as_ref().unwrap().local_name, "AUTH0001");
    // The token's login over the WebSocket is a Ratatoskr entry.
    assert_eq!(entries.last().unwrap().request(), T::AuthStart);
    assert_eq!(entries.last().unwrap().transport, "");
}

/// Logs in as the administrator over `ws`, after `Hello`.
async fn login(ws: &mut Ws) {
    let (scram, first) = ScramClient::start("admin", PASSWORD, ChannelBinding::None).unwrap();
    send(
        ws,
        0,
        Message::AuthStart(v1::AuthStart {
            mechanism: scram.mechanism().into(),
            initial_response: first,
        }),
    )
    .await;
    let Message::AuthChallenge(challenge) = recv(ws).await.unwrap().message else {
        panic!("expected AuthChallenge");
    };
    let (_, last) = scram.respond(&challenge.data).unwrap();
    send(
        ws,
        0,
        Message::AuthResponse(v1::AuthResponse { data: last }),
    )
    .await;
    assert!(matches!(recv(ws).await.unwrap().message, Message::Ready(_)));
}

#[tokio::test]
async fn large_messages_wait_for_login() {
    // Frames up to 1 MiB after login.
    let server = start_framed(Web::default(), false, 1 << 20).await;
    // Before login the server does not read a large message whole: it
    // stops at what the handshake frames may hold, as if the frame were
    // over the 64 KiB handshake limit.
    let mut ws = connect(&server, &[tls::ALPN_HTTP]).await;
    send(&mut ws, 0, hello()).await;
    assert!(matches!(
        recv(&mut ws).await.unwrap().message,
        Message::Welcome(_)
    ));
    let payload: u32 = 512 << 10;
    let mut message = (payload + 6).to_be_bytes().to_vec();
    message.extend_from_slice(&[1, 0, 0, 0, 0, 0]);
    message.resize(message.len() + payload as usize, 0);
    ws.send(WsMessage::Binary(message.into())).await.unwrap();
    match recv(&mut ws).await.unwrap().message {
        Message::Error(e) => {
            assert_eq!(e.local_name, "PROT0004", "{}", e.message);
            let limit = (HANDSHAKE_MAX_FRAME_SIZE + 1).to_string();
            assert!(e.message.contains(&limit), "{}", e.message);
        }
        other => panic!("expected Error, got {other:?}"),
    }
    // After login, the same size is fine.
    let mut ws = connect(&server, &[tls::ALPN_HTTP]).await;
    send(&mut ws, 0, hello()).await;
    recv(&mut ws).await.unwrap();
    login(&mut ws).await;
    let text = "a".repeat(512 << 10);
    let frame = Frame::new(
        1,
        Message::Execute(v1::Execute {
            query: format!("string-length('{text}')"),
            ..Default::default()
        }),
    )
    .to_bytes(1 << 20)
    .unwrap();
    ws.send(WsMessage::Binary(frame.into())).await.unwrap();
    let Message::ResultChunk(chunk) = recv(&mut ws).await.unwrap().message else {
        panic!("expected ResultChunk");
    };
    assert_eq!(chunk.items[0].data, (512 << 10).to_string().as_bytes());
}
