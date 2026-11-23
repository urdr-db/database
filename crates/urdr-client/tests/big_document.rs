//! A document of a few hundred kilobytes stores well within the client's
//! 30-second answer limit, in a debug build on every platform, both in
//! the engine alone and through the server.
//!
//! The Windows release tests saw `documents_and_queries` time out on just
//! such a store. This test tells a slow store apart from a server that
//! never answers.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use urdr_client::{Client, ConnectOptions, v1};
use urdr_engine::{AccessControl, Engine, ScramCredential, StoreMode};
use urdr_server::{Limits, Server, Shared, tls};

const PASSWORD: &str = "correct horse battery";

/// Each step must take less than this.
const LIMIT: Duration = Duration::from_secs(20);

fn document() -> String {
    // The same document as in `documents_and_queries`: about 260 KB.
    format!("<r>{}</r>", "<x>všemír</x>".repeat(20_000))
}

fn access() -> Arc<AccessControl> {
    Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_big_document_stores_in_time() {
    let big = document();
    let mut times = Vec::new();

    // The engine alone.
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path().join("db"), access()).unwrap();
    let a = engine.session("admin");
    a.create_database("dict").unwrap();
    a.create_collection("dict", "c").unwrap();
    let started = Instant::now();
    let data = big.clone().into_bytes();
    tokio::task::spawn_blocking(move || {
        a.store_document("dict", "c/big.xml", StoreMode::Upsert, data)
            .unwrap();
    })
    .await
    .unwrap();
    times.push(("engine store", started.elapsed()));
    drop(engine);

    // Through the server, with a client that waits up to two minutes, so
    // a slow store finishes and a stalled one still shows as a timeout.
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = tls::generate_self_signed(&["localhost".into()]).unwrap();
    let cert_path = dir.path().join("c.pem");
    let key_path = dir.path().join("k.pem");
    std::fs::write(&cert_path, &cert).unwrap();
    std::fs::write(&key_path, &key).unwrap();
    let users = access();
    let shared = Shared {
        backend: Arc::new(Engine::open(dir.path().join("db"), users.clone()).unwrap()),
        users,
        login_secret: vec![7; 32],
        limits: Limits {
            chunk_size: 64 << 10,
            ..Limits::default()
        },
        http: None,
        tokens: Default::default(),
        logins: Default::default(),
        web: Default::default(),
        log: Default::default(),
    };
    let config = tls::server_config(&cert_path, &key_path).unwrap();
    let server = Server::bind("127.0.0.1:0".parse().unwrap(), config, shared)
        .await
        .unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(server.run());
    let mut client = Client::connect(&ConnectOptions {
        ca_pem: Some(cert.into_bytes()),
        max_frame_size: 64 * 1024,
        timeout: Duration::from_secs(120),
        ..ConnectOptions::new(&format!("localhost:{port}"), "admin", PASSWORD)
    })
    .await
    .unwrap();
    client.create_database("dict").await.unwrap();
    client.create_collection("dict", "c").await.unwrap();
    let started = Instant::now();
    let stored = client
        .store_document("dict", "c/big.xml", v1::StoreMode::Upsert, big.as_bytes())
        .await;
    times.push(("server store", started.elapsed()));
    stored.unwrap_or_else(|e| panic!("{e:?} after {times:?}"));
    let started = Instant::now();
    let back = client.retrieve_document("dict", "c/big.xml").await;
    times.push(("server retrieve", started.elapsed()));
    assert_eq!(
        back.unwrap_or_else(|e| panic!("{e:?} after {times:?}")),
        big.as_bytes()
    );

    assert!(times.iter().all(|(_, t)| *t < LIMIT), "{times:?}");
}
