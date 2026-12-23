//! Compacting a database through the engine (decisions 77 and `compaction-schedule`): every
//! resource, index answer and later write survives, the data file shrinks,
//! and imports compact when asked or big.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use urdr_engine::{
    AccessControl, CancelToken, Compaction, DocumentRef, Engine, Grant, OutputMethod, Privilege,
    QueryRequest, ScramCredential, Session, StoreMode,
};

const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

const QUERIES: &[&str] = &[
    "//lemma[. = 'všemír']/ancestor::entry/@num/string()",
    "count(//entry)",
    "//entry[@search = 'vesmir' and num]//lemma",
];

fn engine(root: &Path) -> Engine {
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    Engine::open(root, Arc::new(AccessControl::in_memory(admin))).unwrap()
}

fn answers(s: &Session) -> Vec<Vec<String>> {
    QUERIES
        .iter()
        .map(|q| {
            let request = QueryRequest {
                query: (*q).into(),
                output_method: Some(OutputMethod::Xml),
                context: Some(DocumentRef {
                    database: "dict".into(),
                    path: "haller/1.xml".into(),
                }),
                ..QueryRequest::default()
            };
            s.execute(&request, &CancelToken::new())
                .unwrap()
                .map(|i| String::from_utf8(i.unwrap().data).unwrap())
                .collect()
        })
        .collect()
}

/// Every document of collection `c`, by name, with its bytes.
fn documents(s: &Session) -> Vec<(String, Vec<u8>)> {
    s.list("dict", "c")
        .unwrap()
        .into_iter()
        .map(|r| {
            let data = s
                .retrieve_document("dict", &format!("c/{}", r.name))
                .unwrap();
            (r.name, data.to_vec())
        })
        .collect()
}

fn fill(s: &Session) {
    s.create_database("dict").unwrap();
    s.create_collection("dict", "haller").unwrap();
    s.create_collection("dict", "c").unwrap();
    let haller = std::fs::read(HALLER).unwrap();
    s.store_document("dict", "haller/1.xml", StoreMode::Create, haller.clone())
        .unwrap();
    // Copies that are deleted again leave free pages behind.
    for i in 2..14 {
        let path = format!("haller/{i}.xml");
        s.store_document("dict", &path, StoreMode::Create, haller.clone())
            .unwrap();
    }
    for i in 2..14 {
        s.delete_document("dict", &format!("haller/{i}.xml"))
            .unwrap();
    }
    // Names in scattered order, replaced and deleted, so pages fill
    // unevenly and old versions pile up.
    for round in 0..3u32 {
        for i in 0..150u32 {
            let n = (i * 37) % 150;
            if round > 0 && n % 3 != 0 {
                continue;
            }
            let body = format!("<d n='{n}' r='{round}'>{}</d>", "word ".repeat(40));
            s.store_document(
                "dict",
                &format!("c/{n}.xml"),
                StoreMode::Upsert,
                body.into(),
            )
            .unwrap();
        }
    }
    for n in (0..150u32).step_by(4) {
        s.delete_document("dict", &format!("c/{n}.xml")).unwrap();
    }
}

#[test]
fn compacting_keeps_everything_and_shrinks_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("db");
    let e = engine(&root);
    let a = e.session("admin");
    fill(&a);
    let docs = documents(&a);
    let found = answers(&a);
    assert!(docs.len() > 100 && found[0].len() == 1, "{found:?}");

    let report = a.compact_database("dict").unwrap();
    assert!(report.records > 0);
    assert!(
        report.bytes_after < report.bytes_before,
        "{} bytes became {}",
        report.bytes_before,
        report.bytes_after
    );
    // The copy was swapped in and its directory removed.
    let db_dir = std::fs::read_dir(&root)
        .unwrap()
        .map(|d| d.unwrap().path())
        .find(|p| p.is_dir() && p.join("data.urdr").exists())
        .unwrap();
    assert!(!db_dir.join("compact").exists());
    assert_eq!(documents(&a), docs);
    assert_eq!(answers(&a), found);

    // Writes go on, and everything survives a restart.
    a.store_document("dict", "c/new.xml", StoreMode::Create, b"<new/>".to_vec())
        .unwrap();
    drop((a, e));
    let e = engine(&root);
    let a = e.session("admin");
    assert_eq!(
        &*a.retrieve_document("dict", "c/new.xml").unwrap(),
        b"<new/>"
    );
    a.delete_document("dict", "c/new.xml").unwrap();
    assert_eq!(documents(&a), docs);
    assert_eq!(answers(&a), found);
    // Compacting again, right away, works too.
    a.compact_database("dict").unwrap();
    assert_eq!(documents(&a), docs);
}

/// Stores, deletions and transactions go on while the database is
/// compacted, and none of them is lost, also after a restart.
#[test]
fn writes_go_on_during_a_compaction() {
    const NAMES: usize = 40;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("db");
    let e = engine(&root);
    let a = e.session("admin");
    fill(&a);
    let found = answers(&a);
    let stop = AtomicBool::new(false);
    let want: BTreeMap<String, Vec<u8>> = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..3)
            .map(|w| {
                let (e, stop) = (&e, &stop);
                scope.spawn(move || {
                    let s = e.session("admin");
                    let mut have = BTreeMap::new();
                    let mut n = 0;
                    while !stop.load(Ordering::Relaxed) {
                        n += 1;
                        let name = format!("w{w}-{}.xml", n * 7 % NAMES);
                        let path = format!("c/{name}");
                        let body = format!("<w n=\"{n}\">{}</w>", "vesmír ".repeat(n % 90 + 1));
                        let body = body.into_bytes();
                        if n % 5 == 0 && have.remove(&name).is_some() {
                            s.delete_document("dict", &path).unwrap();
                        } else if n % 7 == 0 {
                            // Two steps: the switch waits for the end.
                            let t = s.begin("dict").unwrap();
                            t.store_document(&path, StoreMode::Upsert, b"<first/>".to_vec())
                                .unwrap();
                            t.store_document(&path, StoreMode::Upsert, body.clone())
                                .unwrap();
                            t.commit().unwrap();
                            have.insert(name, body);
                        } else {
                            s.store_document("dict", &path, StoreMode::Upsert, body.clone())
                                .unwrap();
                            have.insert(name, body);
                        }
                    }
                    have
                })
            })
            .collect();
        for _ in 0..4 {
            // Refused while one of the transactions is open.
            loop {
                match a.compact_database("dict") {
                    Ok(report) => break assert!(report.records > 0),
                    Err(e) => assert!(e.message.contains("transaction is open"), "{e:?}"),
                }
            }
            assert_eq!(answers(&a), found);
        }
        stop.store(true, Ordering::Relaxed);
        writers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    let stored = |s: &Session| -> BTreeMap<String, Vec<u8>> {
        let docs = documents(s).into_iter();
        docs.filter(|(name, _)| name.starts_with('w')).collect()
    };
    assert!(!want.is_empty());
    assert_eq!(stored(&a), want);
    drop((a, e));
    let e = engine(&root);
    assert_eq!(stored(&e.session("admin")), want);
}

#[test]
fn compacting_needs_manage_on_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("dict").unwrap();
    a.create_user("w", "writer password").unwrap();
    a.grant_user(
        "w",
        Grant::Database {
            database: "dict".into(),
            privilege: Privilege::Write,
        },
    )
    .unwrap();
    let w = e.session("w");
    let err = w.compact_database("dict").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:PERM0001", "{err:?}");
    let err = a.compact_database("missing").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0001", "{err:?}");

    // An import by someone who manages only a collection stores, and in
    // the default mode leaves compaction to a manager of the database.
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("1.xml"), "<r>1</r>").unwrap();
    a.create_collection("dict", "c").unwrap();
    a.grant_user(
        "w",
        Grant::Collection {
            database: "dict".into(),
            collection: "c".into(),
            privilege: Privilege::Manage,
        },
    )
    .unwrap();
    let report = w
        .import_with(src.path(), "dict", "c", Compaction::Auto)
        .unwrap();
    assert_eq!((report.stored, report.compacted), (1, None));
    let err = w
        .import_with(src.path(), "dict", "c", Compaction::Always)
        .unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:PERM0001", "{err:?}");
}

#[test]
fn imports_compact_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("dict").unwrap();
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("1.xml"), "<r>one</r>").unwrap();
    std::fs::write(src.path().join("2.xml"), "<r>two</r>").unwrap();

    // Small, so the default leaves the database as it is.
    let report = a.import(src.path(), "dict", "c").unwrap();
    assert_eq!((report.stored, report.bytes), (2, 20));
    assert_eq!(report.compacted, None);
    let report = a
        .import_with(src.path(), "dict", "c", Compaction::Never)
        .unwrap();
    assert_eq!(report.compacted, None);
    let report = a
        .import_with(src.path(), "dict", "c", Compaction::Always)
        .unwrap();
    assert!(report.compacted.unwrap().records > 0);
    assert_eq!(
        &*a.retrieve_document("dict", "c/2.xml").unwrap(),
        b"<r>two</r>"
    );
}
