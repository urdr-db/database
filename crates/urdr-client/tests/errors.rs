//! What the client reports when the network or the server lets it down:
//! nobody listening, a server that never answers, one that hangs up during
//! the handshake, bad CA files and names, and a server that goes away in
//! the middle of a session. Each must be an error the caller can show, not
//! a hang or a panic.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use urdr_client::{Client, ClientError, ConnectOptions, Query};
use urdr_engine::{AccessControl, Engine, ScramCredential};
use urdr_server::{Limits, Server, Shared, tls};

const PASSWORD: &str = "correct horse battery";

fn self_signed() -> Vec<u8> {
    tls::generate_self_signed(&["localhost".into()])
        .unwrap()
        .0
        .into_bytes()
}

fn options(address: &str, ca: Vec<u8>) -> ConnectOptions {
    ConnectOptions {
        ca_pem: Some(ca),
        timeout: Duration::from_secs(2),
        ..ConnectOptions::new(address, "admin", PASSWORD)
    }
}

/// A port nobody listens on: bound, then released.
async fn closed_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

#[tokio::test]
async fn nobody_listening_is_an_io_error_naming_the_address() {
    let port = closed_port().await;
    let address = format!("localhost:{port}");
    let e = Client::connect(&options(&address, self_signed()))
        .await
        .unwrap_err();
    match e {
        ClientError::Io(m) => assert!(m.contains(&address), "{m}"),
        e => panic!("expected an I/O error, got {e:?}"),
    }
}

#[tokio::test]
async fn a_server_that_never_answers_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // Accepts, then says nothing.
    let held = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(socket);
    });
    let started = Instant::now();
    let e = Client::connect(&options(&format!("localhost:{port}"), self_signed()))
        .await
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "waited too long"
    );
    match e {
        ClientError::Io(m) => assert!(m.contains("no answer within 2 s"), "{m}"),
        e => panic!("expected a timeout, got {e:?}"),
    }
    held.abort();
}

#[tokio::test]
async fn a_server_that_hangs_up_during_the_handshake_is_a_tls_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        drop(socket);
    });
    let e = Client::connect(&options(&format!("localhost:{port}"), self_signed()))
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::Tls(_)), "{e:?}");
}

#[tokio::test]
async fn bad_ca_files_and_names_are_configuration_errors() {
    let port = closed_port().await;
    let address = format!("localhost:{port}");

    let e = Client::connect(&options(&address, b"not a certificate".to_vec()))
        .await
        .unwrap_err();
    match e {
        ClientError::Config(m) => assert!(m.contains("no certificate"), "{m}"),
        e => panic!("expected a configuration error, got {e:?}"),
    }

    let broken = b"-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n".to_vec();
    let e = Client::connect(&options(&address, broken))
        .await
        .unwrap_err();
    match e {
        ClientError::Config(m) => assert!(m.contains("bad CA certificate"), "{m}"),
        e => panic!("expected a configuration error, got {e:?}"),
    }

    let e = Client::connect(&ConnectOptions {
        server_name: "not a host name".into(),
        ..options(&address, self_signed())
    })
    .await
    .unwrap_err();
    match e {
        ClientError::Config(m) => assert!(m.contains("not a valid server name"), "{m}"),
        e => panic!("expected a configuration error, got {e:?}"),
    }
}

/// Building the indexes of a big import or a backup leaves the server
/// silent for longer than a login may take. The limit in the options is for
/// connecting and logging in only.
#[test]
fn a_request_may_take_longer_than_the_login_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (server, port, ca) = server_on_own_runtime(dir.path());
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(ask_a_slow_server(port, ca));
    server.shutdown_background();
}

async fn ask_a_slow_server(port: u16, ca: Vec<u8>) {
    const LIMIT: Duration = Duration::from_millis(1500);
    const SILENCE: Duration = Duration::from_millis(3000);

    // Passes bytes on both ways, and holds the server's answers back for
    // `SILENCE` once told to.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let front = listener.local_addr().unwrap().port();
    let slow = Arc::new(AtomicBool::new(false));
    let hold = Arc::clone(&slow);
    let proxy = tokio::spawn(async move {
        let (client, _) = listener.accept().await.unwrap();
        let server = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (mut from_client, mut to_client) = client.into_split();
        let (mut from_server, mut to_server) = server.into_split();
        tokio::spawn(async move { tokio::io::copy(&mut from_client, &mut to_server).await });
        let mut bytes = vec![0; 16 * 1024];
        while let Ok(n @ 1..) = from_server.read(&mut bytes).await {
            if hold.swap(false, Ordering::SeqCst) {
                tokio::time::sleep(SILENCE).await;
            }
            to_client.write_all(&bytes[..n]).await.unwrap();
        }
    });

    let mut client = Client::connect(&ConnectOptions {
        timeout: LIMIT,
        ..options(&format!("localhost:{front}"), ca)
    })
    .await
    .unwrap();
    slow.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let r = client.query(&Query::new("1 + 1")).await.unwrap();
    assert_eq!(r.items.len(), 1);
    assert!(started.elapsed() >= SILENCE, "the answer was not held back");

    proxy.abort();
}

/// The real server on a runtime of its own, so that the test can take it
/// away while a client is logged in.
fn server_on_own_runtime(dir: &std::path::Path) -> (tokio::runtime::Runtime, u16, Vec<u8>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (cert, key) = tls::generate_self_signed(&["localhost".into()]).unwrap();
    let cert_path = dir.join("c.pem");
    let key_path = dir.join("k.pem");
    std::fs::write(&cert_path, &cert).unwrap();
    std::fs::write(&key_path, &key).unwrap();
    let config = tls::server_config(&cert_path, &key_path).unwrap();
    let users = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let shared = Shared {
        backend: Arc::new(Engine::open(dir.join("db"), users.clone()).unwrap()),
        users,
        login_secret: vec![7; 32],
        limits: Limits::default(),
        http: None,
        tokens: Default::default(),
        logins: Default::default(),
        web: Default::default(),
        log: Default::default(),
    };
    let port = runtime.block_on(async {
        let server = Server::bind("127.0.0.1:0".parse().unwrap(), config, shared)
            .await
            .unwrap();
        let port = server.local_addr().unwrap().port();
        tokio::spawn(server.run());
        port
    });
    (runtime, port, cert.into_bytes())
}

#[test]
fn a_server_that_goes_away_mid_session_ends_the_session_with_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (server, port, ca) = server_on_own_runtime(dir.path());
    let client_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut client = client_runtime.block_on(async {
        let mut client = Client::connect(&options(&format!("localhost:{port}"), ca))
            .await
            .unwrap();
        let r = client.query(&Query::new("1 + 1")).await.unwrap();
        assert_eq!(r.items.len(), 1);
        client
    });

    // The server stops: its tasks end and its sockets close.
    server.shutdown_timeout(Duration::from_secs(5));

    client_runtime.block_on(async {
        let started = Instant::now();
        let e = client.query(&Query::new("2 + 2")).await.unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "waited too long"
        );
        assert!(
            matches!(
                e,
                ClientError::Closed | ClientError::Io(_) | ClientError::Tls(_)
            ),
            "{e:?}"
        );
        // And it stays an error, without hanging.
        assert!(client.query(&Query::new("3")).await.is_err());
    });
}
