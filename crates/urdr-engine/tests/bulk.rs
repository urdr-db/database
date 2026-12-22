//! Bulk import mode (decision `bulk-import`): queries in a collection whose
//! value index is deferred give the same answers as with the index, before
//! and after it is built, and imports defer and build it on their own.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, Bulk, CancelToken, Compaction, Engine, FullTextDef, Grant, ImportOptions,
    KeyField, KeyType, Privilege, QueryRequest, ScramCredential, Session, StoreMode,
};

const FIXTURES: &[(&str, &str)] = &[
    ("haller.xml", "haller1_0001-0017.xml"),
    ("sermo.xml", "Sermo_de_die_iudicii.xml"),
];

/// Queries the value index answers when it may: equality and prefix tests
/// on element and attribute values, folded and exact, and ones it does
/// not.
const QUERIES: &[&str] = &[
    "collection('d/c')//lemma[. = 'všemír']/ancestor::entry/@num ! string()",
    "collection('d/c')//entry[@search = 'vesmir']//lemma ! string()",
    "collection('d/c')//lemma[starts-with(., 'vš')] ! string()",
    "count(collection('d/c')//subEntry[@page = '3'])",
    "collection('d/c')//*:p[. = 'Budou tam rozmanité chody.'] ! string()",
    "count(collection('d/c')//entry)",
];

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/fixtures")
            .join(name),
    )
    .unwrap()
}

fn engine(dir: &Path) -> Engine {
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    Engine::open(dir, Arc::new(AccessControl::in_memory(admin))).unwrap()
}

fn answers(s: &Session) -> Vec<Vec<String>> {
    QUERIES
        .iter()
        .map(|q| {
            let request = QueryRequest {
                query: (*q).into(),
                ..QueryRequest::default()
            };
            s.execute(&request, &CancelToken::new())
                .unwrap()
                .map(|i| String::from_utf8(i.unwrap().data).unwrap())
                .collect()
        })
        .collect()
}

fn store_all(s: &Session) {
    for (name, file) in FIXTURES {
        s.store_document("d", &format!("c/{name}"), StoreMode::Upsert, fixture(file))
            .unwrap();
    }
}

/// Searches and lookups a full-text index and a range index answer when
/// they may.
const INDEXED_QUERIES: &[&str] = &[
    "ft:search(collection('d/c')//lemma, 'vesmír') ! string()",
    "count(ft:search(collection('d/c')//lemma, 'v*'))",
    "collection('d/c')//lemma[. = 'všemír'] ! string()",
    "count(collection('d/c')//lemma[. ge 'v'])",
];

fn indexed_answers(s: &Session) -> Vec<Vec<String>> {
    INDEXED_QUERIES
        .iter()
        .map(|q| {
            let request = QueryRequest {
                query: (*q).into(),
                ..QueryRequest::default()
            };
            s.execute(&request, &CancelToken::new())
                .unwrap()
                .map(|i| String::from_utf8(i.unwrap().data).unwrap())
                .collect()
        })
        .collect()
}

fn declare_indexes(s: &Session) {
    s.create_fulltext_index("d", "c", "text", FullTextDef::elements("lemma"))
        .unwrap();
    let field = KeyField {
        expr: ".".into(),
        ty: KeyType::String { collation: None },
    };
    s.create_index("d", "c", "lemma", "//lemma", vec![field])
        .unwrap();
}

/// A bulk import defers the full-text and range indexes too: searches and
/// lookups read the text instead, with the same answers, before and after
/// the build.
#[test]
fn deferred_full_text_and_range_indexes_change_no_answers() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    declare_indexes(&a);
    store_all(&a);
    let want = indexed_answers(&a);
    assert!(want.iter().all(|r| !r.is_empty()), "{want:?}");
    assert_ne!(want[1], ["0"]);

    let dir2 = tempfile::tempdir().unwrap();
    let e2 = engine(dir2.path());
    let b = e2.session("admin");
    b.create_database("d").unwrap();
    b.create_collection("d", "c").unwrap();
    declare_indexes(&b);
    assert!(b.defer_value_index("d", "c").unwrap());
    store_all(&b);
    store_all(&b);
    assert_eq!(indexed_answers(&b), want);
    b.build_value_indexes("d", "c").unwrap();
    assert_eq!(indexed_answers(&b), want);
}

#[test]
fn a_deferred_value_index_changes_no_answers() {
    // The answers with the value index kept as documents are stored.
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    store_all(&a);
    let want = answers(&a);
    assert!(want.iter().all(|r| !r.is_empty()), "{want:?}");
    assert_eq!(want[0], ["1"]);

    // Deferred, stored, replaced: the same answers without the index.
    let dir2 = tempfile::tempdir().unwrap();
    let e2 = engine(dir2.path());
    let b = e2.session("admin");
    b.create_database("d").unwrap();
    b.create_collection("d", "c").unwrap();
    assert!(b.defer_value_index("d", "c").unwrap());
    store_all(&b);
    store_all(&b);
    assert_eq!(answers(&b), want);
    b.build_value_indexes("d", "c").unwrap();
    assert_eq!(answers(&b), want);
    // Built: nothing left deferred, so deferring works again.
    assert!(b.defer_value_index("d", "/c/").unwrap());
    b.build_value_indexes("d", "c").unwrap();

    // Deferring needs write on the collection, and the collection must
    // exist.
    b.create_user("reader", "reader password").unwrap();
    b.grant_user(
        "reader",
        Grant::Database {
            database: "d".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let r = e2.session("reader");
    for code in [
        r.defer_value_index("d", "c").unwrap_err().code,
        r.build_value_indexes("d", "c").unwrap_err().code,
    ] {
        assert_eq!(code.to_string(), "urdr:PERM0001");
    }
    let missing = b.defer_value_index("d", "none").unwrap_err();
    assert_eq!(missing.code.to_string(), "urdr:RES0001");

    // Building pauses every write to the database, so `write` on one
    // collection may defer its index but not build: that needs `manage`
    // on the database.
    b.create_user("writer", "writer password").unwrap();
    b.grant_user(
        "writer",
        Grant::Collection {
            database: "d".into(),
            collection: "c".into(),
            privilege: Privilege::Write,
        },
    )
    .unwrap();
    let w = e2.session("writer");
    assert!(w.defer_value_index("d", "c").unwrap());
    let refused = w.build_value_indexes("d", "c").unwrap_err();
    assert_eq!(refused.code.to_string(), "urdr:PERM0001");
    b.grant_user(
        "writer",
        Grant::Database {
            database: "d".into(),
            privilege: Privilege::Manage,
        },
    )
    .unwrap();
    w.build_value_indexes("d", "c").unwrap();
    assert_eq!(answers(&b), want);
    // Every session holds the engine open, and with it the folder.
    drop((r, w, b));
    drop(e2);

    // A deferred index left unbuilt is built when the database opens.
    let e2 = engine(dir2.path());
    let b = e2.session("admin");
    assert!(b.defer_value_index("d", "c").unwrap());
    store_all(&b);
    drop(b);
    drop(e2);
    let e2 = engine(dir2.path());
    let b = e2.session("admin");
    assert_eq!(answers(&b), want);
}

#[test]
fn imports_defer_the_value_index_when_bulk_mode_applies() {
    let src = tempfile::tempdir().unwrap();
    std::fs::create_dir(src.path().join("sub")).unwrap();
    std::fs::write(src.path().join("haller.xml"), fixture(FIXTURES[0].1)).unwrap();
    std::fs::write(src.path().join("sub/sermo.xml"), fixture(FIXTURES[1].1)).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("d").unwrap();
    // Small: the default keeps the index entry by entry.
    let report = a.import(src.path(), "d", "c").unwrap();
    assert!(!report.bulk && report.stored == 2);
    let options = ImportOptions {
        compaction: Compaction::Never,
        bulk: Bulk::Always,
        ..ImportOptions::default()
    };
    let report = a.import_with(src.path(), "d", "c", options).unwrap();
    assert!(report.bulk && report.stored == 2 && report.compacted.is_none());
    let sermo = "collection('d/c/sub')//*:p[. = 'Budou tam rozmanité chody.'] ! string()";
    let request = QueryRequest {
        query: sermo.into(),
        ..QueryRequest::default()
    };
    let got: Vec<String> = a
        .execute(&request, &CancelToken::new())
        .unwrap()
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect();
    assert!(!got.is_empty());
    // Nothing is left deferred: both collections were built.
    assert!(a.defer_value_index("d", "c").unwrap());
    assert!(a.defer_value_index("d", "c/sub").unwrap());
    a.build_value_indexes("d", "c").unwrap();

    // A user who may write but not manage the database cannot build the
    // index at the end, so asking for bulk mode fails at the build.
    a.create_collection("d", "w").unwrap();
    a.create_user("writer", "writer password").unwrap();
    a.grant_user(
        "writer",
        Grant::Collection {
            database: "d".into(),
            collection: "w".into(),
            privilege: Privilege::Write,
        },
    )
    .unwrap();
    let w = e.session("writer");
    let refused = w.import_with(src.path(), "d", "w", options).unwrap_err();
    assert_eq!(refused.code.to_string(), "urdr:PERM0001");
}
