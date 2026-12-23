//! The free disk space the engine leaves (decision `disk-reserve`): with
//! less free, nothing is added, everything can be read, and there is a way
//! to make room.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, ErrorCode, FullTextDef, KeyField, KeyType,
    OpenOptions, QueryRequest, ScramCredential, Session, StoreMode,
};

/// More than any disk has free.
const MORE_THAN_THERE_IS: u64 = u64::MAX;

fn engine(dir: &Path, disk_reserve_bytes: u64) -> Engine {
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let options = OpenOptions {
        disk_reserve_bytes,
        ..OpenOptions::default()
    };
    Engine::open_with_options(
        dir.join("databases"),
        Arc::new(AccessControl::in_memory(admin)),
        &options,
    )
    .unwrap()
    .with_backups(dir.join("backups"))
    .unwrap()
}

fn query(s: &Session, query: &str) -> Result<String, EngineError> {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())?
        .map(|i| Ok(String::from_utf8(i?.data).unwrap()))
        .collect()
}

#[track_caller]
fn refused<T: std::fmt::Debug>(what: &str, result: Result<T, EngineError>) {
    let e = result.expect_err(what);
    assert_eq!(e.code, ErrorCode::STOR0001, "{what}: {e:?}");
    assert!(e.message.contains("disk_reserve"), "{what}: {e:?}");
}

/// Database `d` with documents `c/1.xml` to `c/4.xml`, whose value index a
/// bulk import left to be built, and a backup.
fn filled(dir: &Path) -> String {
    let e = engine(dir, 0);
    let s = e.session("admin");
    s.create_database("d").unwrap();
    s.create_database("other").unwrap();
    for c in ["c", "gone"] {
        s.create_collection("d", c).unwrap();
    }
    for i in 1..=4 {
        let xml = format!("<a n='{i}'>text</a>");
        s.store_document("d", &format!("c/{i}.xml"), StoreMode::Create, xml.into())
            .unwrap();
    }
    assert!(s.defer_value_index("d", "c").unwrap());
    s.backup_database("d").unwrap().id
}

#[test]
fn an_almost_full_disk_takes_nothing_new_and_lets_go() {
    let dir = tempfile::tempdir().unwrap();
    let backup = filled(dir.path());
    let e = engine(dir.path(), MORE_THAN_THERE_IS);
    let s = e.session("admin");
    let xml = || b"<a n='5'/>".to_vec();

    refused("a database", s.create_database("new"));
    refused("a collection", s.create_collection("d", "new"));
    let stored = s.store_document("d", "c/5.xml", StoreMode::Create, xml());
    refused("a document", stored);
    let stored = s.store_document("d", "c/1.xml", StoreMode::Replace, xml());
    refused("a new version", stored);
    let stored = s.store_binary("d", "c/5.bin", StoreMode::Create, vec![0; 9]);
    refused("a file", stored);
    let field = KeyField {
        expr: "@n".into(),
        ty: KeyType::String { collation: None },
    };
    let made = s.create_index("d", "c", "n", "//a", vec![field]);
    refused("a range index", made);
    let made = s.create_fulltext_index("d", "c", "text", FullTextDef::elements("a"));
    refused("a full-text index", made);
    let built = s.build_value_indexes("d", "c");
    assert!(built.as_ref().unwrap_err().message.contains("are stored"));
    refused("the value indexes", built);
    for change in [
        "insert node <b/> into doc('d/c/1.xml')/a",
        "put(<a/>, 'd/c/5.xml')",
        "urdr:rename-document('d/c/1.xml', 'd/c/5.xml')",
    ] {
        refused(change, query(&s, change));
    }
    refused("a backup", s.backup_database("d"));
    refused("a restore", s.restore_database("d", &backup, "new"));
    refused("an upload", s.start_backup_upload("d"));

    // Nothing of it was done, and all can be read.
    assert_eq!(
        query(&s, "sort(collection('d/c')/a/@n/string())").unwrap(),
        "1234"
    );
    assert_eq!(s.databases().unwrap(), ["d", "other"]);

    // Every way to make room is open.
    s.delete_document("d", "c/1.xml").unwrap();
    query(&s, "urdr:delete-document('d/c/2.xml')").unwrap();
    let t = s.begin("d").unwrap();
    refused(
        "a document in a transaction",
        t.store_document("c/5.xml", StoreMode::Create, xml()),
    );
    t.delete_document("c/3.xml").unwrap();
    t.commit().unwrap();
    s.drop_collection("d", "gone").unwrap();
    assert!(s.compact_database("d").unwrap().records > 0);
    s.delete_backup("d", &backup).unwrap();
    s.drop_database("other").unwrap();
    assert_eq!(query(&s, "collection('d/c')/a/@n/string()").unwrap(), "4");
}

/// What is sent counts with what it takes on disk, not only what is free
/// before it.
#[test]
fn what_would_use_the_reserve_up_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    filled(dir.path());
    // Half a gigabyte may be used. Other tests use the disk meanwhile, so
    // it must not be close.
    let free = fs4::available_space(dir.path()).unwrap();
    let e = engine(dir.path(), free.saturating_sub(512 << 20));
    let s = e.session("admin");
    s.store_document("d", "c/5.xml", StoreMode::Create, b"<a/>".to_vec())
        .unwrap();
    let upload = s.start_backup_upload("d").unwrap();
    s.write_backup_upload("d", &upload, "backup.json", 0, b"{")
        .unwrap();

    let big = |mib: usize| vec![0; mib << 20];
    let stored = s.store_document("d", "c/6.xml", StoreMode::Create, big(256));
    refused("a big document", stored);
    let stored = s.store_binary("d", "c/6.bin", StoreMode::Create, big(512));
    refused("a big file", stored);
    refused(
        "a big piece",
        s.write_backup_upload("d", &upload, "database/data.urdr", 0, &big(1024)),
    );
    s.cancel_backup_upload("d", &upload).unwrap();
}

/// The database opens although there is no room to build what a bulk
/// import left, and builds it when there is.
#[test]
fn indexes_wait_for_room_and_do_not_keep_a_database_closed() {
    let dir = tempfile::tempdir().unwrap();
    filled(dir.path());
    let on = |reserve: u64| {
        let e = engine(dir.path(), reserve);
        assert!(e.unavailable_databases().is_empty());
        let s = e.session("admin");
        assert_eq!(
            query(&s, "collection('d/c')/a[@n = '3']/string()").unwrap(),
            "text"
        );
        // Whether the index was there to be put off.
        s.defer_value_index("d", "c").unwrap()
    };
    assert!(!on(MORE_THAN_THERE_IS));
    assert!(on(0));
}
