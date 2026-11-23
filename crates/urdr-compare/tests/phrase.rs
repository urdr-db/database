//! The `phrase` lookup on Urdr (FT-03): the full-text index answers it, as
//! `EXPLAIN` shows, and it finds the same elements as the own-text check
//! alone, which is how BaseX matches.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use urdr_compare::urdr::{Urdr, WORDS};
use urdr_compare::workload::{Kind, corpus_files, pick};
use urdr_compare::{Database, string_literal};
use urdr_engine::{AccessControl, Engine, ScramCredential};
use urdr_server::{Limits, Server, Shared, tls};

const PASSWORD: &str = "correct horse battery";
const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

/// Starts a server on its own thread; returns its port and certificate.
fn start(dir: &std::path::Path) -> (u16, std::path::PathBuf) {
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
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let server = Server::bind("127.0.0.1:0".parse().unwrap(), config, shared)
                .await
                .unwrap();
            tx.send(server.local_addr().unwrap().port()).unwrap();
            server.run().await;
        });
    });
    (rx.recv().unwrap(), cert_path)
}

#[test]
fn phrases_use_the_full_text_index() {
    let dir = tempfile::tempdir().unwrap();
    let corpus = dir.path().join("corpus");
    std::fs::create_dir(&corpus).unwrap();
    std::fs::copy(HALLER, corpus.join("haller.xml")).unwrap();
    let (port, ca) = start(dir.path());
    let mut urdr = Urdr::connect(
        &format!("localhost:{port}"),
        Some(&ca),
        "admin",
        PASSWORD,
        "dict",
    )
    .unwrap();
    urdr.load(&corpus).unwrap();

    let lookups: Vec<_> = pick(&corpus_files(&corpus).unwrap(), 20)
        .unwrap()
        .into_iter()
        .filter(|l| l.kind == Kind::Phrase)
        .collect();
    assert_eq!(lookups.len(), 20);
    let mut found = 0;
    for l in &lookups {
        let query = urdr.query_text(l, false).unwrap();
        let plan = urdr.explain(&query).unwrap();
        assert!(
            plan.contains("FullTextScan #0 fulltext-index phrases //lemma | //example"),
            "{plan}"
        );
        let (text, _) = urdr.run(l, &query).unwrap();
        assert!(text.contains("<mark>"), "{}: {text}", l.value);

        // The own-text check alone, with no full-text search. The first
        // word narrows the elements first, since `replace` is slow in a
        // debug build.
        let v = string_literal(&l.value);
        let first = string_literal(l.value.split(' ').next().unwrap());
        let own_text = format!(
            "{WORDS} count((collection('dict/dict')//(lemma | example)\
             [text()[contains(., {first}, 'urn:urdr:collation:fold')]]\
             [some $t in text() satisfies contains(concat(' ', local:words($t), ' '), \
             concat(' ', local:words({v}), ' '), 'urn:urdr:collation:fold')])[position() le 20])"
        );
        let (expected, _) = urdr.run(l, &own_text).unwrap();
        let (count, _) = urdr.run(l, &urdr.query_text(l, true).unwrap()).unwrap();
        assert_eq!(count, expected, "{}", l.value);
        found += count.parse::<u64>().unwrap();
    }
    assert!(found >= 20, "every phrase comes from an example");
}
