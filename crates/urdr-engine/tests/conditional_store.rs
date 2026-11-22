//! Saving only if nobody changed a document since it was read (decision
//! `conditional-store`): versions, `store_document_if`, `store_binary_if`
//! and `delete_document_if`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, Engine, EngineError, Grant, Privilege, Resource, ScramCredential, StoreMode,
    Version,
};

const PASSWORD: &str = "a long enough password";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let engine = open(&dir);
    let a = engine.session("admin");
    a.create_database("dict").unwrap();
    a.create_collection("dict", "c").unwrap();
    (dir, engine)
}

fn open(dir: &tempfile::TempDir) -> Engine {
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    Engine::open(dir.path().join("db"), Arc::new(access)).unwrap()
}

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

fn text(engine: &Engine, path: &str) -> String {
    let bytes = engine
        .session("admin")
        .retrieve_document("dict", path)
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn a_stale_save_is_refused_and_changes_nothing() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let first = s
        .store_document("dict", "c/1.xml", StoreMode::Create, b"<a>1</a>".to_vec())
        .unwrap();
    let (_, read) = s.retrieve_document_versioned("dict", "c/1.xml").unwrap();
    assert_eq!(read, first);

    // Someone else saves meanwhile.
    let theirs = s
        .store_document("dict", "c/1.xml", StoreMode::Upsert, b"<a>2</a>".to_vec())
        .unwrap();
    assert_ne!(theirs, first);

    let stale = s.store_document_if(
        "dict",
        "c/1.xml",
        StoreMode::Upsert,
        b"<a>mine</a>".to_vec(),
        Some(&read),
    );
    let e = stale.unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:RES0004");
    assert!(e.message.contains("c/1.xml"), "{}", e.message);
    assert_eq!(text(&engine, "c/1.xml"), "<a>2</a>");

    // With the current version the save goes through, with a new version.
    let mine = s
        .store_document_if(
            "dict",
            "c/1.xml",
            StoreMode::Replace,
            b"<a>mine</a>".to_vec(),
            Some(&theirs),
        )
        .unwrap();
    assert_ne!(mine, theirs);
    assert_eq!(text(&engine, "c/1.xml"), "<a>mine</a>");

    // Without an expected version, a store is unconditional as before.
    s.store_document_if("dict", "c/1.xml", StoreMode::Upsert, b"<b/>".to_vec(), None)
        .unwrap();
}

#[test]
fn storing_the_same_content_again_still_gives_a_new_version() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let doc = b"<a/>".to_vec();
    let v1 = s
        .store_document("dict", "c/1.xml", StoreMode::Upsert, doc.clone())
        .unwrap();
    let v2 = s
        .store_document("dict", "c/1.xml", StoreMode::Upsert, doc)
        .unwrap();
    assert_ne!(v1, v2);
}

#[test]
fn a_deleted_and_recreated_document_does_not_get_its_old_version_back() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let old = s
        .store_document("dict", "c/1.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    s.delete_document("dict", "c/1.xml").unwrap();

    // Deleted meanwhile: the expected version no longer exists.
    let gone = s.store_document_if(
        "dict",
        "c/1.xml",
        StoreMode::Upsert,
        b"<b/>".to_vec(),
        Some(&old),
    );
    assert_eq!(code(gone), "urdr:RES0004");

    let new = s
        .store_document("dict", "c/1.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    assert_ne!(new, old);
    let stale = s.store_document_if(
        "dict",
        "c/1.xml",
        StoreMode::Upsert,
        b"<b/>".to_vec(),
        Some(&old),
    );
    assert_eq!(code(stale), "urdr:RES0004");
}

#[test]
fn the_store_mode_is_checked_before_the_version() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let v = s
        .store_document("dict", "c/1.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    let create = s.store_document_if(
        "dict",
        "c/1.xml",
        StoreMode::Create,
        b"<a/>".to_vec(),
        Some(&v),
    );
    assert_eq!(code(create), "urdr:RES0002");
    let replace = s.store_document_if(
        "dict",
        "c/2.xml",
        StoreMode::Replace,
        b"<a/>".to_vec(),
        Some(&v),
    );
    assert_eq!(code(replace), "urdr:RES0001");
    // A version of another document does not match this one.
    let other = s.store_document_if(
        "dict",
        "c/2.xml",
        StoreMode::Upsert,
        b"<a/>".to_vec(),
        Some(&v),
    );
    assert_eq!(code(other), "urdr:RES0004");
    // Nor does text that is no version at all.
    let junk = s.store_document_if(
        "dict",
        "c/1.xml",
        StoreMode::Upsert,
        b"<a/>".to_vec(),
        Some(&Version::new("not a version")),
    );
    assert_eq!(code(junk), "urdr:RES0004");
}

#[test]
fn binary_resources_have_versions_too() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let v1 = s
        .store_binary("dict", "c/scan.png", StoreMode::Create, vec![1, 2, 3])
        .unwrap();
    let (found, read) = s.retrieve_versioned("dict", "c/scan.png").unwrap();
    assert_eq!(found, Resource::Binary(vec![1, 2, 3]));
    assert_eq!(read, v1);
    let v2 = s
        .store_binary_if("dict", "c/scan.png", StoreMode::Upsert, vec![4], Some(&v1))
        .unwrap();
    let stale = s.store_binary_if("dict", "c/scan.png", StoreMode::Upsert, vec![5], Some(&v1));
    assert_eq!(code(stale), "urdr:RES0004");
    assert_eq!(
        s.retrieve("dict", "c/scan.png").unwrap(),
        Resource::Binary(vec![4])
    );
    // XML and binary share one name space, and so one version each.
    s.store_document_if(
        "dict",
        "c/scan.png",
        StoreMode::Upsert,
        b"<x/>".to_vec(),
        Some(&v2),
    )
    .unwrap();
}

#[test]
fn deletes_check_the_version_too() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let old = s
        .store_document("dict", "c/1.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    let new = s
        .store_document("dict", "c/1.xml", StoreMode::Upsert, b"<b/>".to_vec())
        .unwrap();
    let stale = s.delete_document_if("dict", "c/1.xml", Some(&old));
    assert_eq!(code(stale), "urdr:RES0004");
    assert_eq!(text(&engine, "c/1.xml"), "<b/>");
    s.delete_document_if("dict", "c/1.xml", Some(&new)).unwrap();
    // Gone: with a version, that is a conflict; without, not found.
    let again = s.delete_document_if("dict", "c/1.xml", Some(&new));
    assert_eq!(code(again), "urdr:RES0004");
    assert_eq!(code(s.delete_document("dict", "c/1.xml")), "urdr:RES0001");
}

#[test]
fn listings_show_the_version_reads_give() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let v = s
        .store_document("dict", "c/1.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    let listed = s.list("dict", "c").unwrap();
    assert_eq!(listed[0].version, v);
}

#[test]
fn versions_survive_a_restart_and_a_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let v = {
        let engine = open(&dir);
        let a = engine.session("admin");
        a.create_database("dict").unwrap();
        a.create_collection("dict", "c").unwrap();
        a.store_document("dict", "c/1.xml", StoreMode::Create, b"<a/>".to_vec())
            .unwrap()
    };
    let engine = open(&dir);
    let a = engine.session("admin");
    assert_eq!(
        a.retrieve_document_versioned("dict", "c/1.xml").unwrap().1,
        v
    );
    a.compact_database("dict").unwrap();
    assert_eq!(
        a.retrieve_document_versioned("dict", "c/1.xml").unwrap().1,
        v
    );
    // A new store after the restart never reuses a version.
    let next = a
        .store_document("dict", "c/2.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    assert_ne!(next, v);
}

#[test]
fn a_user_who_may_not_write_learns_nothing_from_the_check() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    let v = a
        .store_document("dict", "c/1.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    a.create_user("reader", PASSWORD).unwrap();
    a.grant_user(
        "reader",
        Grant::Collection {
            database: "dict".into(),
            collection: "c".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let r = engine.session("reader");
    let refused = r.store_document_if(
        "dict",
        "c/1.xml",
        StoreMode::Upsert,
        b"<b/>".to_vec(),
        Some(&Version::new("0")),
    );
    assert_eq!(code(refused), "urdr:PERM0001");
    let refused = r.delete_document_if("dict", "c/1.xml", Some(&v));
    assert_eq!(code(refused), "urdr:PERM0001");
}
