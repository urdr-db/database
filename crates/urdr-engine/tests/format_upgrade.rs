//! Data-format versions and upgrades (decision `format-upgrade`, PR-01):
//! a database written by an earlier build is upgraded and opens, and a
//! backup made by one is restored; a database of another version is
//! refused with `urdr:STOR0002`; an upgrade backs the database up, runs
//! its steps and records the new version.
#![allow(clippy::unwrap_used)]

use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DATA_FORMAT_VERSION, DocumentRef, Engine, ErrorCode, OutputMethod,
    QueryRequest, ScramCredential, Session, StoreMode, UpgradeStep,
};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/format");

fn access() -> Arc<AccessControl> {
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    Arc::new(AccessControl::in_memory(admin))
}

fn engine(dir: &Path) -> Result<Engine, urdr_engine::EngineError> {
    Engine::open(dir.join("databases"), access()).and_then(|e| e.with_backups(dir.join("backups")))
}

/// Unpacks the gzipped databases folder `name` of `testdata/format` into
/// `<dir>/databases`.
fn unpack(name: &str, dir: &Path) {
    let from = Path::new(FIXTURES).join(name);
    for db in std::fs::read_dir(&from).unwrap() {
        let db = db.unwrap();
        let to = dir.join("databases").join(db.file_name());
        std::fs::create_dir_all(&to).unwrap();
        for f in std::fs::read_dir(db.path()).unwrap() {
            let f = f.unwrap();
            let file_name = f.file_name().into_string().unwrap();
            let Some(plain) = file_name.strip_suffix(".gz") else {
                continue;
            };
            let mut bytes = Vec::new();
            flate2::read::GzDecoder::new(std::fs::File::open(f.path()).unwrap())
                .read_to_end(&mut bytes)
                .unwrap();
            std::fs::write(to.join(plain), bytes).unwrap();
        }
    }
}

fn query(s: &Session, db: &str, path: &str, q: &str) -> String {
    let request = QueryRequest {
        query: q.into(),
        output_method: Some(OutputMethod::Xml),
        context: Some(DocumentRef {
            database: db.into(),
            path: path.into(),
        }),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())
        .unwrap()
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect()
}

#[test]
fn a_database_from_before_versioning_is_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    unpack("v1-before-versioning", dir.path());
    // Until then it is refused.
    let refused = engine(dir.path()).unwrap_err();
    assert_eq!(refused.code, ErrorCode::STOR0002);
    for check in [true, false] {
        let reports = Engine::upgrade(dir.path().join("databases"), None, 1 << 20, check).unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!((reports[0].from, reports[0].to), (1, DATA_FORMAT_VERSION));
    }
    let e = engine(dir.path()).unwrap();
    let s = e.session("admin");
    for i in 1..=3 {
        let stored = s
            .retrieve_document("letters", &format!("c/{i}.xml"))
            .unwrap();
        let text = String::from_utf8(stored.to_vec()).unwrap();
        // As the earlier build gave it back.
        let want = format!(
            "<?xml-model href=\"letter.rng\"?>\n<letter xmlns=\"urn:example:letters\" n=\"{i}\"><!-- a comment --><p>Dear \u{e9}mile, letter {i}.</p><![CDATA[<raw>]]></letter>"
        );
        assert!(text.contains(&want), "{text}");
    }
    assert_eq!(
        query(
            &s,
            "letters",
            "c/2.xml",
            "declare namespace l = 'urn:example:letters'; string(/l:letter/@n)"
        ),
        "2"
    );
    // It takes writes, and keeps them across a restart.
    s.store_document(
        "letters",
        "c/4.xml",
        StoreMode::Create,
        b"<letter n=\"4\"/>".to_vec(),
    )
    .unwrap();
    drop((s, e));
    let e = engine(dir.path()).unwrap();
    assert_eq!(e.session("admin").list("letters", "c").unwrap().len(), 4);
}

/// Runs `q` with no context item, each item as text.
fn run(s: &Session, q: &str) -> Vec<String> {
    let request = QueryRequest {
        query: q.into(),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())
        .unwrap()
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect()
}

/// The last 0.3 release: a database written by 0.3.1 with a range index,
/// a full-text index, a nested collection, a binary resource, a replaced
/// and a deleted document keeps all of it in an upgrade.
#[test]
fn a_database_from_0_3_opens_with_its_indexes() {
    let dir = tempfile::tempdir().unwrap();
    unpack("v1-0.3.1", dir.path());
    let root = dir.path().join("databases");
    let reports =
        Engine::upgrade(&root, Some(&dir.path().join("backups")), 1 << 20, false).unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].database, "dict");
    assert_eq!((reports[0].from, reports[0].to), (1, DATA_FORMAT_VERSION));

    let e = engine(dir.path()).unwrap();
    let s = e.session("admin");
    check_0_3(&s);
    drop((s, e));
    let e = engine(dir.path()).unwrap();
    let s = e.session("admin");
    assert_eq!(
        run(
            &s,
            "collection('dict/entries')/entry[form/orth = 'kočka']/string(@n)"
        ),
        ["5"]
    );
    let mut found = run(
        &s,
        "ft:search(collection('dict/entries')//sense, 'nebe') ! string(ancestor::entry/@n)",
    );
    found.sort();
    assert_eq!(found, ["0", "5"]);

    // The backup the upgrade made holds the old format. Restoring it
    // brings the copy up to date, and leaves the backup as it is.
    let backup = reports[0].backup.clone().unwrap();
    for name in ["before", "again"] {
        s.restore_database("dict", &backup.id, name).unwrap();
        assert_eq!(s.list(name, "entries").unwrap().len(), 6);
    }
    s.drop_database("dict").unwrap();
    s.restore_database("dict", &backup.id, "dict").unwrap();
    check_0_3(&s);
}

/// Holds database `dict` to what 0.3.1 stored in it, then edits it.
fn check_0_3(s: &Session) {
    let mut names: Vec<_> = s
        .list("dict", "entries")
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["0.xml", "1.xml", "2.xml", "3.xml", "4.xml", "figure.png"]
    );
    let old: Vec<_> = s
        .list("dict", "entries/old")
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(old, ["kept.xml"]);

    let text = |path: &str| {
        String::from_utf8(s.retrieve_document("dict", path).unwrap().to_vec()).unwrap()
    };
    let first = text("entries/0.xml");
    assert!(
        first.contains(
            "<?xml-model href=\"entry.rng\"?>\n<entry n=\"0\"><!-- 0.3 --><form><orth>nebe</orth></form><sense>Slovo \u{17e} nebe, <![CDATA[<raw>]]>.</sense></entry>"
        ),
        "{first}"
    );
    assert!(text("entries/1.xml").contains("druhé znění"));
    match s.retrieve("dict", "entries/figure.png").unwrap() {
        urdr_engine::Resource::Binary(bytes) => assert_eq!(bytes, (0u8..=255).collect::<Vec<_>>()),
        urdr_engine::Resource::Xml(_) => panic!("figure.png came back as XML"),
    }

    let indexes = s.indexes("dict", "entries").unwrap();
    let entries = indexes.iter().find(|i| i.collection == "entries").unwrap();
    assert_eq!(entries.range.len(), 1);
    assert_eq!(entries.range[0].name, "orth");
    assert_eq!(entries.full_text.len(), 1);
    assert_eq!(entries.full_text[0].0, "text");
    assert_eq!(
        run(
            s,
            "collection('dict/entries')/entry[form/orth = 'pes']/string(@n)"
        ),
        ["3"]
    );
    let mut found = run(
        s,
        "ft:search(collection('dict/entries')//sense, 'nebe') ! string(ancestor::entry/@n)",
    );
    found.sort();
    assert_eq!(found, ["0"]);
    // The index dropped the replaced text of 1.xml.
    assert!(run(s, "ft:search(collection('dict/entries')//sense, 'země')").is_empty());

    // An update query edits a document in place, and its version, which
    // was its ID in the old format, becomes another.
    let (_, version) = s
        .retrieve_document_versioned("dict", "entries/2.xml")
        .unwrap();
    let edit = QueryRequest {
        query: "replace value of node /entry/form/orth with 'edited'".into(),
        context: Some(DocumentRef {
            database: "dict".into(),
            path: "entries/2.xml".into(),
        }),
        ..QueryRequest::default()
    };
    let done = s.execute_update(&edit, &CancelToken::new()).unwrap();
    assert_eq!(done.documents_changed, 1);
    let (_, edited) = s
        .retrieve_document_versioned("dict", "entries/2.xml")
        .unwrap();
    assert_ne!(edited, version);
    assert_eq!(
        run(
            s,
            "collection('dict/entries')/entry[form/orth = 'edited']/string(@n)"
        ),
        ["2"]
    );

    // It takes writes that the indexes see.
    s.store_document(
        "dict",
        "entries/5.xml",
        StoreMode::Create,
        "<entry n=\"5\"><form><orth>kočka</orth></form><sense>Kočka a nebe.</sense></entry>"
            .as_bytes()
            .to_vec(),
    )
    .unwrap();
}

/// A database made by this build, closed.
fn made(dir: &Path) {
    let e = engine(dir).unwrap();
    let s = e.session("admin");
    s.create_database("dict").unwrap();
    s.create_collection("dict", "c").unwrap();
    for i in 0..20 {
        s.store_document(
            "dict",
            &format!("c/{i}.xml"),
            StoreMode::Create,
            format!("<entry n=\"{i}\"><form>word {i}</form></entry>").into_bytes(),
        )
        .unwrap();
    }
}

#[test]
fn a_current_database_needs_no_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    made(dir.path());
    let reports = Engine::upgrade(
        dir.path().join("databases"),
        Some(&dir.path().join("backups")),
        1 << 20,
        false,
    )
    .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].database, "dict");
    assert_eq!(
        (reports[0].from, reports[0].to),
        (DATA_FORMAT_VERSION, DATA_FORMAT_VERSION)
    );
    assert!(reports[0].backup.is_none());
    assert!(!dir.path().join("backups").join("dict").exists());
}

fn keep(_: &str, _: &[u8], v: Vec<u8>) -> Result<Option<Vec<u8>>, String> {
    Ok(Some(v))
}

fn fail(_: &str, _: &[u8], _: Vec<u8>) -> Result<Option<Vec<u8>>, String> {
    Err("stand-in step failed".into())
}

const NEXT: u32 = DATA_FORMAT_VERSION + 1;

#[test]
fn an_upgrade_backs_up_then_records_the_new_version() {
    let dir = tempfile::tempdir().unwrap();
    made(dir.path());
    let root = dir.path().join("databases");
    let backups = dir.path().join("backups");
    let steps = [UpgradeStep {
        from: DATA_FORMAT_VERSION,
        map: keep,
    }];
    // A check changes nothing.
    let checked = Engine::upgrade_with(&root, Some(&backups), 1 << 20, true, &steps, NEXT).unwrap();
    assert_eq!(
        (checked[0].from, checked[0].to),
        (DATA_FORMAT_VERSION, NEXT)
    );
    assert!(checked[0].backup.is_none());
    engine(dir.path()).unwrap();

    let done = Engine::upgrade_with(&root, Some(&backups), 1 << 20, false, &steps, NEXT).unwrap();
    assert_eq!((done[0].from, done[0].to), (DATA_FORMAT_VERSION, NEXT));
    let backup = done[0].backup.clone().unwrap();
    assert_eq!(backup.database, "dict");
    // Running it again finds nothing to do.
    let again = Engine::upgrade_with(&root, Some(&backups), 1 << 20, false, &steps, NEXT).unwrap();
    assert_eq!((again[0].from, again[0].to), (NEXT, NEXT));
    assert!(again[0].backup.is_none());

    // This build does not read the newer format.
    let e = engine(dir.path()).unwrap_err();
    assert_eq!(e.code, ErrorCode::STOR0002);
    assert!(e.message.contains("newer"), "{}", e.message);
    let e = Engine::upgrade(&root, None, 1 << 20, true).unwrap_err();
    assert_eq!(e.code, ErrorCode::STOR0002);

    // The backup holds the database as it was, in the old format.
    std::fs::rename(&root, dir.path().join("upgraded")).unwrap();
    let e = engine(dir.path()).unwrap();
    let s = e.session("admin");
    s.restore_database("dict", &backup.id, "dict").unwrap();
    assert_eq!(s.list("dict", "c").unwrap().len(), 20);
    assert_eq!(
        query(&s, "dict", "c/7.xml", "string(/entry/form)"),
        "word 7"
    );
}

#[test]
fn a_failed_or_missing_step_leaves_the_database_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    made(dir.path());
    let root = dir.path().join("databases");
    let e = Engine::upgrade_with(&root, None, 1 << 20, false, &[], NEXT).unwrap_err();
    assert_eq!(e.code, ErrorCode::STOR0002);
    assert!(e.message.contains("cannot upgrade"), "{}", e.message);
    let steps = [UpgradeStep {
        from: DATA_FORMAT_VERSION,
        map: fail,
    }];
    let e = Engine::upgrade_with(&root, None, 1 << 20, false, &steps, NEXT).unwrap_err();
    assert!(e.message.contains("stand-in step failed"), "{}", e.message);
    assert!(!root.join("dict").join("compact").exists());
    // Still the current format, with its documents.
    let e = engine(dir.path()).unwrap();
    let s = e.session("admin");
    assert_eq!(s.list("dict", "c").unwrap().len(), 20);
}
