//! Binary resources and listing (P1-20, for the HTTP API of P1-23).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, Engine, EngineError, Grant, Privilege, Resource, ResourceKind, ScramCredential,
    StoreMode,
};

const PASSWORD: &str = "a long enough password";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("dict").unwrap();
    a.create_database("other").unwrap();
    for c in ["a", "a/sub", "b"] {
        a.create_collection("dict", c).unwrap();
    }
    (dir, engine)
}

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

#[test]
fn binary_resources_round_trip() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    // Every byte value, and more than one storage part.
    let data: Vec<u8> = (0..5000u32).map(|i| (i % 256) as u8).collect();
    s.store_binary("dict", "a/scan.png", StoreMode::Create, data.clone())
        .unwrap();
    assert_eq!(
        s.retrieve("dict", "a/scan.png").unwrap(),
        Resource::Binary(data.clone())
    );
    s.store_binary("dict", "a/empty.bin", StoreMode::Create, Vec::new())
        .unwrap();
    assert_eq!(
        s.retrieve("dict", "a/empty.bin").unwrap(),
        Resource::Binary(Vec::new())
    );

    // Modes work as for XML documents.
    let again = s.store_binary("dict", "a/scan.png", StoreMode::Create, vec![1]);
    assert_eq!(code(again), "urdr:RES0002");
    let missing = s.store_binary("dict", "a/none.bin", StoreMode::Replace, vec![1]);
    assert_eq!(code(missing), "urdr:RES0001");

    // XML and binary share one name space.
    let xml = s.retrieve_document("dict", "a/scan.png");
    let e = xml.unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:RES0001");
    assert!(e.message.contains("binary"), "{}", e.message);
    s.store_document("dict", "a/scan.png", StoreMode::Upsert, b"<x/>".to_vec())
        .unwrap();
    assert_eq!(
        s.retrieve("dict", "a/scan.png").unwrap(),
        Resource::Xml(Arc::from(&b"<x/>"[..]))
    );

    s.delete_document("dict", "a/empty.bin").unwrap();
    assert_eq!(code(s.retrieve("dict", "a/empty.bin")), "urdr:RES0001");
}

#[test]
fn binary_resources_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
        Engine::open(dir.path(), Arc::new(access)).unwrap()
    };
    {
        let s = open().session("admin");
        s.create_database("d").unwrap();
        s.create_collection("d", "c").unwrap();
        s.store_binary("d", "c/b", StoreMode::Create, vec![0, 255, 7])
            .unwrap();
    }
    let s = open().session("admin");
    assert_eq!(
        s.retrieve("d", "c/b").unwrap(),
        Resource::Binary(vec![0, 255, 7])
    );
}

#[test]
fn listing() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    s.store_document("dict", "a/2.xml", StoreMode::Create, b"<two/>".to_vec())
        .unwrap();
    s.store_document("dict", "a/1.xml", StoreMode::Create, b"<one/>".to_vec())
        .unwrap();
    s.store_binary("dict", "a/scan.png", StoreMode::Create, vec![1, 2, 3])
        .unwrap();
    s.store_document("dict", "a/sub/3.xml", StoreMode::Create, b"<x/>".to_vec())
        .unwrap();

    assert_eq!(s.databases().unwrap(), ["dict", "other"]);
    assert_eq!(s.collections("dict").unwrap(), ["a", "a/sub", "b"]);
    assert!(s.collections("other").unwrap().is_empty());
    assert_eq!(code(s.collections("none")), "urdr:RES0001");

    let list = s.list("dict", "a").unwrap();
    let names: Vec<_> = list.iter().map(|r| (r.name.as_str(), r.kind)).collect();
    assert_eq!(
        names,
        [
            ("1.xml", ResourceKind::Xml),
            ("2.xml", ResourceKind::Xml),
            ("scan.png", ResourceKind::Binary),
        ]
    );
    assert_eq!(list[2].size, 3);
    assert!(list[0].created > 0 && list[0].changed >= list[0].created);
    assert!(s.list("dict", "b").unwrap().is_empty());
    assert_eq!(code(s.list("dict", "c")), "urdr:RES0001");
}

#[test]
fn listing_shows_only_what_a_user_may_read() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_user("u", PASSWORD).unwrap();
    a.store_document("dict", "a/1.xml", StoreMode::Create, b"<x/>".to_vec())
        .unwrap();
    let u = engine.session("u");
    assert!(u.databases().unwrap().is_empty());
    assert_eq!(code(u.list("dict", "a")), "urdr:PERM0001");
    // The same answer whether the database exists or not.
    assert_eq!(code(u.collections("dict")), "urdr:PERM0001");
    assert_eq!(code(u.collections("none")), "urdr:PERM0001");

    a.grant_user(
        "u",
        Grant::Collection {
            database: "dict".into(),
            collection: "a".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    assert_eq!(u.databases().unwrap(), ["dict"]);
    assert_eq!(u.collections("dict").unwrap(), ["a", "a/sub"]);
    assert_eq!(u.list("dict", "a").unwrap().len(), 1);
    assert_eq!(code(u.list("dict", "b")), "urdr:PERM0001");
    let binary = u.store_binary("dict", "a/b.bin", StoreMode::Create, vec![1]);
    assert_eq!(code(binary), "urdr:PERM0001");
}
