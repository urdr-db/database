//! The server under load (P1-22 acceptance): 1,000 concurrent idle
//! connections and 50 active query streams.
//!
//! Linux only: the test holds about 2,000 sockets in one process (both
//! ends of every connection), more than the default open-file limit of a
//! macOS shell (256). CI and the reference machine run Linux.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinSet;
use urdr_client::{Client, ConnectOptions, Query, v1};
use urdr_engine::{AccessControl, Engine, ScramCredential};
use urdr_server::{Limits, Server, Shared, tls};

const PASSWORD: &str = "correct horse battery";
const IDLE: usize = 1_000;
const ACTIVE: usize = 50;
/// Elements in the queried document; each query streams all of them.
const ELEMENTS: usize = 5_000;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_thousand_idle_connections_and_fifty_active_streams() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = tls::generate_self_signed(&["localhost".into()]).unwrap();
    let cert_path = dir.path().join("c.pem");
    let key_path = dir.path().join("k.pem");
    std::fs::write(&cert_path, &cert).unwrap();
    std::fs::write(&key_path, &key).unwrap();
    let config = tls::server_config(&cert_path, &key_path).unwrap();
    let users = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let shared = Shared {
        backend: Arc::new(Engine::open(dir.path().join("db"), users.clone()).unwrap()),
        users,
        login_secret: vec![7; 32],
        // Small chunks, so every result takes many frames, and no cap on
        // connections: they all come from one address, far more than a
        // real client opens.
        limits: Limits {
            chunk_size: 16 << 10,
            max_connections: 0,
            max_connections_per_address: 0,
            ..Limits::default()
        },
        http: None,
        tokens: Default::default(),
        logins: Default::default(),
        web: Default::default(),
        log: Default::default(),
    };
    let server = Server::bind("127.0.0.1:0".parse().unwrap(), config, shared)
        .await
        .unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(server.run());
    let options = ConnectOptions {
        ca_pem: Some(cert.into_bytes()),
        timeout: Duration::from_secs(120),
        ..ConnectOptions::new(&format!("localhost:{port}"), "admin", PASSWORD)
    };

    let mut admin = Client::connect(&options).await.unwrap();
    admin.create_database("d").await.unwrap();
    admin.create_collection("d", "c").await.unwrap();
    let mut doc = String::from("<r>");
    for i in 0..ELEMENTS {
        write!(doc, "<e n=\"{i}\">entry number {i} of the load test</e>").unwrap();
    }
    doc.push_str("</r>");
    admin
        .store_document("d", "c/1.xml", v1::StoreMode::Create, doc.as_bytes())
        .await
        .unwrap();

    // Open and log in all connections, a hundred at a time.
    let started = Instant::now();
    let mut idle = Vec::with_capacity(IDLE);
    while idle.len() < IDLE {
        let mut batch = JoinSet::new();
        for _ in 0..100.min(IDLE - idle.len()) {
            let options = options.clone();
            batch.spawn(async move { Client::connect(&options).await });
        }
        for client in batch.join_all().await {
            idle.push(client.expect("connection and login"));
        }
    }
    eprintln!("{IDLE} connections logged in in {:?}", started.elapsed());

    // Fifty of them stream the whole document at once, three times each,
    // while the rest stay idle.
    let started = Instant::now();
    let mut active = JoinSet::new();
    for mut client in idle.drain(..ACTIVE) {
        active.spawn(async move {
            for _ in 0..3 {
                let result = client
                    .query(&Query::new("//e").context("d", "c/1.xml"))
                    .await
                    .unwrap();
                assert_eq!(result.items.len(), ELEMENTS);
                assert_eq!(
                    result.items[ELEMENTS - 1].text(),
                    format!(
                        "<e n=\"{0}\">entry number {0} of the load test</e>",
                        ELEMENTS - 1
                    )
                );
            }
            client
        });
    }
    let done = active.join_all().await;
    eprintln!(
        "{ACTIVE} x 3 streams of {ELEMENTS} items in {:?}",
        started.elapsed()
    );

    // Every idle connection is still served.
    let mut check = JoinSet::new();
    for mut client in idle.into_iter().chain(done) {
        check.spawn(async move {
            let result = client.query(&Query::new("'still here'")).await.unwrap();
            assert_eq!(result.items[0].text(), "still here");
            client.close().await.unwrap();
        });
    }
    assert_eq!(check.join_all().await.len(), IDLE);
}
