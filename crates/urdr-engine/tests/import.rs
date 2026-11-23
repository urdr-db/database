//! Bulk import of a folder tree through the engine API.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use std::path::Path;

use urdr_engine::{AccessControl, Engine, ImportKind, ScramCredential, import_kind};

#[test]
fn import_kinds_go_by_extension() {
    assert_eq!(import_kind(Path::new("a/b.XML")), ImportKind::Xml);
    assert_eq!(import_kind(Path::new("tei.rng")), ImportKind::Xml);
    assert_eq!(import_kind(Path::new("t.xslt")), ImportKind::Xml);
    assert_eq!(import_kind(Path::new("m.xqm")), ImportKind::Binary);
    assert_eq!(import_kind(Path::new("p.xpath")), ImportKind::Binary);
    assert_eq!(import_kind(Path::new("README.md")), ImportKind::Skip);
    assert_eq!(import_kind(Path::new("xml")), ImportKind::Skip);
}

#[test]
fn imports_a_folder_tree_with_the_users_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let engine = Engine::open(
        dir.path().join("db"),
        Arc::new(AccessControl::in_memory(admin)),
    )
    .unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();

    let src = tempfile::tempdir().unwrap();
    let root = src.path();
    std::fs::create_dir_all(root.join("x/y")).unwrap();
    std::fs::write(root.join("1.xml"), "<r>1</r>").unwrap();
    std::fs::write(root.join("bad.xml"), "<r>").unwrap();
    std::fs::write(root.join("readme.md"), "#").unwrap();
    std::fs::write(root.join("x/y/2.xml"), "<r>2</r>").unwrap();

    let report = a.import(root, "d", "c").unwrap();
    assert_eq!((report.stored, report.collections), (2, 3));
    assert_eq!(report.skipped, [root.join("readme.md")]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].1.code.to_string(), "urdr:DOC0001");
    assert_eq!(
        &*a.retrieve_document("d", "c/x/y/2.xml").unwrap(),
        b"<r>2</r>"
    );
    // Again: nothing new to create, documents replaced.
    let again = a.import(root, "d", "c").unwrap();
    assert_eq!((again.stored, again.collections), (2, 0));

    // Schemas and stylesheets are stored as XML, query files byte for
    // byte (decision `folder-import`).
    std::fs::write(root.join("s.XSD"), "<schema/>").unwrap();
    std::fs::write(root.join("q.xq"), "1 + 1").unwrap();
    let more = a.import(root, "d", "c").unwrap();
    assert_eq!(more.stored, 4);
    assert!(matches!(
        a.retrieve("d", "c/s.XSD").unwrap(),
        urdr_engine::Resource::Xml(_)
    ));
    assert!(matches!(
        a.retrieve("d", "c/q.xq").unwrap(),
        urdr_engine::Resource::Binary(b) if b == b"1 + 1"
    ));

    // A user without write permission stores nothing.
    a.create_user("reader", "reader password").unwrap();
    let r = engine.session("reader");
    let e = r.import(root, "d", "c").unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:PERM0001", "{e:?}");
}
