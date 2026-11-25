//! Bulk import of a folder tree through the engine API.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use std::path::Path;

use urdr_engine::{
    AccessControl, Engine, ImportFiles, ImportKind, ImportOptions, ScramCredential, import_kind,
    import_kind_with, is_exist_contents,
};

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

#[test]
fn import_kinds_with_all_files() {
    let all = |p: &str| import_kind_with(Path::new(p), ImportFiles::All);
    let known = |p: &str| import_kind_with(Path::new(p), ImportFiles::Known);
    assert_eq!(all("scan.jpg"), ImportKind::Binary);
    assert_eq!(all("LICENSE"), ImportKind::Binary);
    assert_eq!(all("a.xml"), ImportKind::Xml);
    assert_eq!(all("m.xqm"), ImportKind::Binary);
    assert_eq!(all(".DS_Store"), ImportKind::Skip);
    assert_eq!(all("x/thumbs.DB"), ImportKind::Skip);
    assert_eq!(all("Desktop.ini"), ImportKind::Skip);
    assert_eq!(known("scan.jpg"), ImportKind::Skip);
    assert_eq!(known("a.xml"), ImportKind::Xml);
}

#[test]
fn imports_every_file_when_asked_and_skips_exist_descriptors() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let engine = Engine::open(
        dir.path().join("db"),
        Arc::new(AccessControl::in_memory(admin)),
    )
    .unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();

    // An eXist-db backup folder: documents, a facsimile, a descriptor.
    let src = tempfile::tempdir().unwrap();
    let root = src.path();
    std::fs::create_dir_all(root.join("img")).unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join("1.xml"), "<r>1</r>").unwrap();
    std::fs::write(
        root.join("__contents__.xml"),
        r#"<collection xmlns="http://exist.sourceforge.net/NS/exist" name="/db/c"/>"#,
    )
    .unwrap();
    std::fs::write(root.join("img/f1.jpg"), [0xff, 0xd8, 0xff, 0x00]).unwrap();
    std::fs::write(root.join(".DS_Store"), "x").unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref").unwrap();
    assert!(is_exist_contents(&root.join("__contents__.xml")));
    assert!(!is_exist_contents(&root.join("1.xml")));

    // By default: the document only; the descriptor and the image are
    // skipped.
    let known = a.import(root, "d", "c").unwrap();
    assert_eq!(known.stored, 1);
    assert!(known.skipped.contains(&root.join("__contents__.xml")));
    assert!(known.skipped.contains(&root.join("img/f1.jpg")));
    assert!(a.retrieve("d", "c/__contents__.xml").is_err());

    // With every file: the image byte for byte, hidden entries skipped.
    let options = ImportOptions {
        files: ImportFiles::All,
        ..ImportOptions::default()
    };
    let all = a.import_with(root, "d", "c", options).unwrap();
    assert_eq!(all.stored, 2, "{:?}", all.failed);
    assert!(matches!(
        a.retrieve("d", "c/img/f1.jpg").unwrap(),
        urdr_engine::Resource::Binary(b) if b == [0xff, 0xd8, 0xff, 0x00]
    ));
    let mut skipped = all.skipped.clone();
    skipped.sort();
    assert_eq!(
        skipped,
        [
            root.join(".DS_Store"),
            root.join(".git"),
            root.join("__contents__.xml")
        ]
    );
    assert!(a.retrieve("d", "c/.git/HEAD").is_err());

    // A single file named as the source is stored as binary.
    let one = a
        .import_with(&root.join("img/f1.jpg"), "d", "c", options)
        .unwrap();
    assert_eq!(one.stored, 1);
}
