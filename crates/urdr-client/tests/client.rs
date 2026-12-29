//! The client against a real server over TLS.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use urdr_client::{
    Bulk, Client, ClientError, Compaction, ConnectOptions, Grant, Holder, ImportFiles,
    ImportOptions, Privilege, Query, Transform, v1,
};
use urdr_engine::{AccessControl, Engine, ScramCredential};
use urdr_server::{Limits, Server, Shared, tls};

const PASSWORD: &str = "correct horse battery";

struct TestServer {
    port: u16,
    ca: Vec<u8>,
    _dir: tempfile::TempDir,
}

async fn start() -> TestServer {
    start_with(|e| e).await
}

/// [`start`], with the engine changed by `setup` first.
async fn start_with(setup: impl FnOnce(Engine) -> Engine) -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = tls::generate_self_signed(&["localhost".into()]).unwrap();
    let cert_path = dir.path().join("c.pem");
    let key_path = dir.path().join("k.pem");
    std::fs::write(&cert_path, &cert).unwrap();
    std::fs::write(&key_path, &key).unwrap();
    let config = tls::server_config(&cert_path, &key_path).unwrap();
    let users = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let shared = Shared {
        backend: Arc::new(setup(
            Engine::open(dir.path().join("db"), users.clone()).unwrap(),
        )),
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
    let server = Server::bind("127.0.0.1:0".parse().unwrap(), config, shared)
        .await
        .unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(server.run());
    TestServer {
        port,
        ca: cert.into_bytes(),
        _dir: dir,
    }
}

fn options(server: &TestServer, user: &str, password: &str) -> ConnectOptions {
    ConnectOptions {
        ca_pem: Some(server.ca.clone()),
        ..ConnectOptions::new(&format!("localhost:{}", server.port), user, password)
    }
}

async fn admin(server: &TestServer) -> Client {
    Client::connect(&options(server, "admin", PASSWORD))
        .await
        .unwrap()
}

#[tokio::test]
async fn documents_and_queries() {
    let server = start().await;
    let mut db = admin(&server).await;
    assert_eq!(db.user(), "admin");
    db.create_database("dict").await.unwrap();
    db.create_collection("dict", "c").await.unwrap();
    let doc = "<r><e n=\"1\">a</e><e n=\"2\">b</e></r>";
    db.store_document("dict", "c/1.xml", v1::StoreMode::Create, doc.as_bytes())
        .await
        .unwrap();
    assert_eq!(
        db.retrieve_document("dict", "c/1.xml").await.unwrap(),
        doc.as_bytes()
    );

    let r = db
        .query(&Query::new("//e").context("dict", "c/1.xml"))
        .await
        .unwrap();
    let texts: Vec<String> = r.items.iter().map(|i| i.text()).collect();
    assert_eq!(texts, ["<e n=\"1\">a</e>", "<e n=\"2\">b</e>"]);
    assert_eq!(r.items[0].kind, v1::ItemKind::Element);

    // The plan comes back as one string item, and the query is not run.
    let q = Query::new("//e").context("dict", "c/1.xml");
    let r = db.query(&q.clone().explain(true)).await.unwrap();
    assert_eq!(r.items.len(), 1);
    assert_eq!(r.items[0].kind, v1::ItemKind::Atomic);
    assert_eq!(r.items[0].type_name, "xs:string");
    let plan = db.explain(&q).await.unwrap();
    assert_eq!(plan, r.items[0].text());
    assert!(plan.contains("IndexScan"), "{plan}");

    let r = db
        .query(
            &Query::new("declare variable $x external; $x")
                .variable("x", vec![v1::value_item::Kind::Integer(21)]),
        )
        .await
        .unwrap();
    assert_eq!(r.items[0].text(), "21");
    assert_eq!(r.items[0].type_name, "xs:integer");

    let e = db.query(&Query::new("1 +")).await.unwrap_err();
    assert_eq!(e.code(), Some("err:XPST0003"));
    let ClientError::Server(e) = e else { panic!() };
    assert!(e.span.is_some());
    assert!(!e.fatal);

    // A document bigger than a frame travels in pieces both ways.
    let big = format!("<r>{}</r>", "<x>všemír</x>".repeat(20_000));
    let mut small = Client::connect(&ConnectOptions {
        max_frame_size: 64 * 1024,
        ..options(&server, "admin", PASSWORD)
    })
    .await
    .unwrap();
    small
        .store_document("dict", "c/big.xml", v1::StoreMode::Upsert, big.as_bytes())
        .await
        .unwrap();
    assert_eq!(
        small.retrieve_document("dict", "c/big.xml").await.unwrap(),
        big.as_bytes()
    );
    let r = small
        .query(&Query::new("/r").context("dict", "c/big.xml"))
        .await
        .unwrap();
    assert_eq!(r.items.len(), 1);
    assert_eq!(r.items[0].data.len(), big.len());

    db.delete_document("dict", "c/1.xml").await.unwrap();
    let e = db.retrieve_document("dict", "c/1.xml").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"));
    db.close().await.unwrap();
}

#[tokio::test]
async fn users_roles_and_grants() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("notes").await.unwrap();
    db.create_user("ada", "ada's long password").await.unwrap();
    db.create_role("readers").await.unwrap();
    db.add_role("ada", "readers").await.unwrap();
    let read = Grant::database(Privilege::Read, "notes");
    db.grant(&Holder::Role("readers".into()), &read)
        .await
        .unwrap();
    let users = db.list_users().await.unwrap();
    assert_eq!(users[1].name, "ada");
    assert_eq!(users[1].roles, ["readers"]);
    let roles = db.list_roles().await.unwrap();
    assert_eq!(roles[0].grants, std::slice::from_ref(&read));
    assert_eq!(read.to_string(), "read on database notes");
    // The sandbox grants (decision 59) travel like the others.
    let files = Grant::server(Privilege::Files);
    db.grant(&Holder::User("ada".into()), &files).await.unwrap();
    let users = db.list_users().await.unwrap();
    assert_eq!(users[1].grants, std::slice::from_ref(&files));
    db.revoke(&Holder::User("ada".into()), &files)
        .await
        .unwrap();
    assert!(
        db.grant(
            &Holder::User("ada".into()),
            &Grant::database(Privilege::Network, "notes")
        )
        .await
        .is_err()
    );

    let mut ada = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap();
    let e = ada.drop_database("notes").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"));
    // Any user may read their own privileges, roles' grants included.
    let mine = ada.privileges().await.unwrap();
    assert_eq!(mine.user, "ada");
    assert_eq!(mine.roles, ["readers"]);
    assert_eq!(mine.grants, std::slice::from_ref(&read));
    assert_eq!(db.privileges().await.unwrap().roles, ["admin"]);
    ada.set_password("ada", "ada's new password").await.unwrap();
    assert!(matches!(
        ada.set_password("ada", "short").await,
        Err(ClientError::Config(_))
    ));

    let e = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:AUTH0001"));
    db.revoke(&Holder::Role("readers".into()), &read)
        .await
        .unwrap();
    db.drop_role("readers").await.unwrap();
    db.drop_user("ada").await.unwrap();
}

#[tokio::test]
async fn untrusted_certificates_are_refused() {
    let server = start().await;
    let other = tls::generate_self_signed(&["localhost".into()]).unwrap().0;
    let e = Client::connect(&ConnectOptions {
        ca_pem: Some(other.into_bytes()),
        ..options(&server, "admin", PASSWORD)
    })
    .await
    .unwrap_err();
    assert!(matches!(e, ClientError::Tls(_)), "{e:?}");
}

#[tokio::test]
async fn import_a_folder_tree() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let src = tempfile::tempdir().unwrap();
    let root = src.path();
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    std::fs::write(root.join("1.xml"), "<r>1</r>").unwrap();
    std::fs::write(root.join("notes.txt"), "not xml").unwrap();
    std::fs::write(root.join("broken.xml"), "<r>").unwrap();
    std::fs::write(root.join("a/2.XML"), "<r>2</r>").unwrap();
    std::fs::write(root.join("a/b/3.xml"), "<r>3</r>").unwrap();

    let report = db.import(root, "dict", "new").await.unwrap();
    assert_eq!(report.stored, 3);
    // `new`, `new/a` and `new/a/b`.
    assert_eq!(report.collections, 3);
    assert_eq!(report.skipped, [root.join("notes.txt")]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, root.join("broken.xml"));
    assert_eq!(report.failed[0].1.code(), Some("urdr:DOC0001"));
    assert_eq!(
        db.retrieve_document("dict", "new/a/b/3.xml").await.unwrap(),
        b"<r>3</r>"
    );

    // Again, with a changed file: collections are reused and documents
    // replaced.
    std::fs::write(root.join("1.xml"), "<r>one</r>").unwrap();
    let again = db.import(root, "dict", "new").await.unwrap();
    assert_eq!((again.stored, again.collections), (3, 0));
    assert_eq!(
        db.retrieve_document("dict", "new/1.xml").await.unwrap(),
        b"<r>one</r>"
    );

    // A single file goes into the collection.
    let one = db
        .import(&root.join("a/2.XML"), "dict", "new/a/b")
        .await
        .unwrap();
    assert_eq!(one.stored, 1);
    assert!(db.retrieve_document("dict", "new/a/b/2.XML").await.is_ok());

    // Schemas and stylesheets are stored as XML, query files byte for
    // byte (decision `folder-import`).
    std::fs::write(root.join("letters.xsl"), "<stylesheet/>").unwrap();
    std::fs::write(root.join("count.xq"), "count(collection())").unwrap();
    let more = db.import(root, "dict", "new").await.unwrap();
    assert_eq!(more.stored, 5);
    assert_eq!(more.skipped, [root.join("notes.txt")]);
    let xsl = db.retrieve("dict", "new/letters.xsl").await.unwrap();
    assert_eq!(xsl.kind, urdr_client::v1::ResourceKind::Xml);
    let xq = db.retrieve("dict", "new/count.xq").await.unwrap();
    assert_eq!(xq.kind, urdr_client::v1::ResourceKind::Binary);
    assert_eq!(xq.data, b"count(collection())");

    // A collection whose parent is missing cannot be created.
    let e = db.import(root, "dict", "missing/child").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e:?}");
}

#[tokio::test]
async fn import_every_file_when_asked() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("ed").await.unwrap();
    let src = tempfile::tempdir().unwrap();
    let root = src.path();
    std::fs::create_dir_all(root.join("facs")).unwrap();
    std::fs::write(root.join("1.xml"), "<r>1</r>").unwrap();
    std::fs::write(
        root.join("__contents__.xml"),
        r#"<collection xmlns="http://exist.sourceforge.net/NS/exist" name="/db/ed"/>"#,
    )
    .unwrap();
    std::fs::write(root.join("facs/p1.png"), [0x89, b'P', b'N', b'G']).unwrap();
    std::fs::write(root.join(".hidden"), "x").unwrap();

    let known = db.import(root, "ed", "c").await.unwrap();
    assert_eq!(known.stored, 1);
    assert!(known.skipped.contains(&root.join("__contents__.xml")));
    assert!(known.skipped.contains(&root.join("facs/p1.png")));

    let options = ImportOptions {
        files: ImportFiles::All,
        ..ImportOptions::default()
    };
    let all = db.import_with(root, "ed", "c", options).await.unwrap();
    assert_eq!(all.stored, 2, "{:?}", all.failed);
    let mut skipped = all.skipped.clone();
    skipped.sort();
    assert_eq!(
        skipped,
        [root.join(".hidden"), root.join("__contents__.xml")]
    );
    let png = db.retrieve("ed", "c/facs/p1.png").await.unwrap();
    assert_eq!(png.kind, urdr_client::v1::ResourceKind::Binary);
    assert_eq!(png.data, [0x89, b'P', b'N', b'G']);
}

#[tokio::test]
async fn imports_keep_two_documents_in_flight() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let src = tempfile::tempdir().unwrap();
    let root = src.path();
    // Ten files, the fifth broken, in a folder and a sub-folder: answers
    // come back for the right files, and the sub-collection is created
    // only after the folder's stores are answered.
    std::fs::create_dir(root.join("sub")).unwrap();
    for dir in [root.to_owned(), root.join("sub")] {
        for i in 0..10 {
            let text = if i == 4 {
                "<r>".to_owned()
            } else {
                format!("<r>{i}</r>")
            };
            std::fs::write(dir.join(format!("{i}.xml")), text).unwrap();
        }
    }
    let report = db.import(root, "dict", "c").await.unwrap();
    assert_eq!((report.stored, report.collections), (18, 2));
    let failed: Vec<_> = report.failed.iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(failed, [root.join("4.xml"), root.join("sub/4.xml")]);
    for (_, e) in &report.failed {
        assert_eq!(e.code(), Some("urdr:DOC0001"), "{e:?}");
    }
    assert_eq!(
        db.retrieve_document("dict", "c/sub/9.xml").await.unwrap(),
        b"<r>9</r>"
    );
    // The connection is in step afterwards.
    let r = db
        .query(&Query::new("count(collection('dict/c'))"))
        .await
        .unwrap();
    assert_eq!(r.items[0].text(), "18");
    // A collection that is missing is reported before the document is
    // found not to be well-formed, as before the parse moved.
    let e = db
        .store_document("dict", "none/x.xml", v1::StoreMode::Upsert, b"<r>")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn import_does_not_follow_links() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let src = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.xml"), "<s/>").unwrap();
    std::os::unix::fs::symlink(outside.path(), src.path().join("out")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.xml"), src.path().join("s.xml"))
        .unwrap();
    let report = db.import(src.path(), "dict", "c").await.unwrap();
    assert_eq!(report.stored, 0);
    assert_eq!(report.skipped.len(), 2);
}

#[tokio::test]
async fn a_database_s_indexes_are_checked_on_request() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let r = db.check_indexes("dict").await.unwrap();
    assert_eq!((r.documents, r.entries, r.problem_count), (0, 0, 0));
    db.create_collection("dict", "c").await.unwrap();
    db.store_document(
        "dict",
        "c/1.xml",
        v1::StoreMode::Upsert,
        b"<r a='1'>one</r>",
    )
    .await
    .unwrap();
    let r = db.check_indexes("dict").await.unwrap();
    assert_eq!((r.documents, r.problem_count, r.waiting_count), (1, 0, 0));
    assert!(r.entries > 0, "{r:?}");
    assert!(r.problems.is_empty() && r.waiting.is_empty(), "{r:?}");

    // A deferred index is named, not checked.
    db.defer_value_index("dict", "c").await.unwrap();
    let r = db.check_indexes("dict").await.unwrap();
    assert_eq!((r.problem_count, r.waiting_count), (0, 1));
    assert_eq!(r.waiting, ["c"]);
    let e = db.check_indexes("missing").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e:?}");
}

#[tokio::test]
async fn compact_on_request_and_after_imports() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let src = tempfile::tempdir().unwrap();
    let root = src.path();
    std::fs::write(root.join("1.xml"), "<r>one</r>").unwrap();

    // Small: the default leaves the database as it is.
    let report = db.import(root, "dict", "c").await.unwrap();
    assert_eq!((report.stored, report.bytes), (1, 10));
    assert!(report.compacted.is_none());
    let report = db
        .import_with(root, "dict", "c", Compaction::Always)
        .await
        .unwrap();
    assert!(report.compacted.unwrap().records > 0);
    let report = db
        .import_with(root, "dict", "c", Compaction::Never)
        .await
        .unwrap();
    assert!(report.compacted.is_none());

    let r = db.compact_database("dict").await.unwrap();
    assert!(r.records > 0 && r.bytes_after > 0, "{r:?}");
    assert_eq!(
        db.retrieve_document("dict", "c/1.xml").await.unwrap(),
        b"<r>one</r>"
    );
    let e = db.compact_database("missing").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e:?}");
}

#[tokio::test]
async fn bulk_imports_build_the_value_index_at_their_end() {
    // Decision `bulk-import`.
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let src = tempfile::tempdir().unwrap();
    let root = src.path();
    std::fs::create_dir(root.join("a")).unwrap();
    std::fs::write(root.join("1.xml"), "<e><lemma>všemír</lemma></e>").unwrap();
    std::fs::write(root.join("a/2.xml"), "<e><lemma>bratr</lemma></e>").unwrap();
    let lemmas = async |db: &mut Client, collection: &str, word: &str| -> Vec<String> {
        let q = format!("collection('dict/{collection}')//lemma[. = '{word}']/string()");
        let r = db.query(&Query::new(&q)).await.unwrap();
        r.items.iter().map(urdr_client::Item::text).collect()
    };

    // Small: the default keeps the index entry by entry.
    let report = db.import(root, "dict", "c").await.unwrap();
    assert!(!report.bulk && report.stored == 2);
    let bulk = ImportOptions {
        compaction: Compaction::Never,
        bulk: Bulk::Always,
        ..ImportOptions::default()
    };
    let report = db.import_with(root, "dict", "c", bulk).await.unwrap();
    assert!(report.bulk && report.stored == 2 && report.compacted.is_none());
    assert_eq!(lemmas(&mut db, "c", "všemír").await, ["všemír"]);
    assert_eq!(lemmas(&mut db, "c/a", "bratr").await, ["bratr"]);

    // By hand: each document is found as soon as it is stored, before the
    // index is built and after.
    db.defer_value_index("dict", "c").await.unwrap();
    db.store_document(
        "dict",
        "c/3.xml",
        v1::StoreMode::Create,
        "<e><lemma>vesmír</lemma></e>".as_bytes(),
    )
    .await
    .unwrap();
    assert_eq!(lemmas(&mut db, "c", "vesmír").await, ["vesmír"]);
    db.build_value_indexes("dict", "c").await.unwrap();
    assert_eq!(lemmas(&mut db, "c", "vesmír").await, ["vesmír"]);

    // Both need at least `write` on the collection, which must exist.
    let e = db.defer_value_index("dict", "none").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e:?}");
    db.create_user("ada", "ada's long password").await.unwrap();
    db.grant(
        &Holder::User("ada".into()),
        &Grant::database(Privilege::Read, "dict"),
    )
    .await
    .unwrap();
    let mut ada = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap();
    for e in [
        ada.defer_value_index("dict", "c").await.unwrap_err(),
        ada.build_value_indexes("dict", "c").await.unwrap_err(),
    ] {
        assert_eq!(e.code(), Some("urdr:PERM0001"), "{e:?}");
    }

    // Building pauses every write to the database, so `write` on the
    // collection may defer its index but not build it: that needs
    // `manage` on the database.
    db.grant(
        &Holder::User("ada".into()),
        &Grant::collection(Privilege::Write, "dict", "c"),
    )
    .await
    .unwrap();
    ada.defer_value_index("dict", "c").await.unwrap();
    let e = ada.build_value_indexes("dict", "c").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e:?}");
    // Asked for, bulk mode then fails at the build.
    let e = ada.import_with(root, "dict", "c", bulk).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e:?}");
    db.grant(
        &Holder::User("ada".into()),
        &Grant::database(Privilege::Manage, "dict"),
    )
    .await
    .unwrap();
    ada.build_value_indexes("dict", "c").await.unwrap();
    assert_eq!(lemmas(&mut ada, "c", "vesmír").await, ["vesmír"]);
}

#[tokio::test]
async fn queries_search_whole_collections() {
    // Decision `collection-uris`: no context document needed.
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dictdb").await.unwrap();
    db.create_collection("dictdb", "dict").await.unwrap();
    for (name, word) in [("b.xml", "bratr"), ("a.xml", "auto")] {
        let doc = format!("<dict><entry search=\"{word}\"><lemma>{word}</lemma></entry></dict>");
        db.store_document(
            "dictdb",
            &format!("dict/{name}"),
            v1::StoreMode::Create,
            doc.as_bytes(),
        )
        .await
        .unwrap();
    }
    let texts = |r: urdr_client::QueryResult| -> Vec<String> {
        r.items.iter().map(urdr_client::Item::text).collect()
    };
    let r = db
        .query(&Query::new("collection('dictdb/dict')//lemma/string()"))
        .await
        .unwrap();
    assert_eq!(texts(r), ["auto", "bratr"]);
    let r = db
        .query(&Query::new(
            "collection('dictdb/dict')//entry[@search = 'bratr']/lemma/string()",
        ))
        .await
        .unwrap();
    assert_eq!(texts(r), ["bratr"]);
    let r = db
        .query(&Query::new("doc('dictdb/dict/a.xml')//lemma/string()"))
        .await
        .unwrap();
    assert_eq!(texts(r), ["auto"]);
}

#[tokio::test]
async fn fulltext_indexes() {
    // FT-03: a client declares an index and `ft:search` uses it.
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dictdb").await.unwrap();
    db.create_collection("dictdb", "dict").await.unwrap();
    for (name, text) in [
        ("a.xml", "černý pes"),
        ("b.xml", "pes a kočka"),
        ("c.xml", "honí psa"),
    ] {
        let doc = format!("<dict><entry><def>{text}</def></entry></dict>");
        db.store_document(
            "dictdb",
            &format!("dict/{name}"),
            v1::StoreMode::Create,
            doc.as_bytes(),
        )
        .await
        .unwrap();
    }
    let index = v1::CreateFullTextIndex {
        database: "dictdb".into(),
        collection: "dict".into(),
        name: "defs".into(),
        units: vec!["//def".into()],
        language: "cs".into(),
        ..v1::CreateFullTextIndex::default()
    };
    db.create_fulltext_index(index.clone()).await.unwrap();
    let e = db.create_fulltext_index(index.clone()).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0002"), "{e}");
    let e = db
        .create_fulltext_index(v1::CreateFullTextIndex {
            name: "other".into(),
            language: "tlh".into(),
            ..index.clone()
        })
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:INDX0001"), "{e}");

    // The index is listed as declared.
    let listed = db.list_indexes("dictdb", "").await.unwrap();
    assert_eq!(
        listed,
        [v1::CollectionIndexes {
            collection: "dict".into(),
            value_index: true,
            value_index_deferred: false,
            full_text: vec![v1::FullTextIndexInfo {
                name: "defs".into(),
                units: vec!["//def".into()],
                language: "cs".into(),
                ..v1::FullTextIndexInfo::default()
            }],
            range: Vec::new(),
        }]
    );

    let q = "ft:search(collection('dictdb/dict')//def, '\"černý pes\"') ! string()";
    let plan = db.explain(&Query::new(q)).await.unwrap();
    assert!(
        plan.contains("FullTextScan #0 fulltext-index defs"),
        "{plan}"
    );
    let r = db.query(&Query::new(q)).await.unwrap();
    let texts: Vec<String> = r.items.iter().map(urdr_client::Item::text).collect();
    assert_eq!(texts, ["černý pes"]);

    db.drop_fulltext_index("dictdb", "dict", "defs")
        .await
        .unwrap();
    let plan = db.explain(&Query::new(q)).await.unwrap();
    assert!(!plan.contains("FullTextScan"), "{plan}");
    let listed = db.list_indexes("dictdb", "dict").await.unwrap();
    assert!(listed[0].full_text.is_empty(), "{listed:?}");
    let e = db
        .drop_fulltext_index("dictdb", "dict", "defs")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e}");

    // FT-07: an index with lemmas answers searches by lemma.
    db.create_fulltext_index(v1::CreateFullTextIndex {
        name: "lemmas".into(),
        lemmas: true,
        ..index.clone()
    })
    .await
    .unwrap();
    let listed = db.list_indexes("dictdb", "dict").await.unwrap();
    assert!(listed[0].full_text[0].lemmas, "{listed:?}");
    let q = "ft:search(collection('dictdb/dict')//def, 'pes', map { 'lemma': true() }) ! string()";
    let plan = db.explain(&Query::new(q)).await.unwrap();
    assert!(
        plan.contains("FullTextScan #0 fulltext-index lemmas"),
        "{plan}"
    );
    let r = db.query(&Query::new(q)).await.unwrap();
    let mut texts: Vec<String> = r.items.iter().map(urdr_client::Item::text).collect();
    texts.sort();
    assert_eq!(texts, ["honí psa", "pes a kočka", "černý pes"]);
}

/// Range indexes and the value index switch (decision `index-admin`).
#[tokio::test]
async fn range_indexes_and_the_value_index_switch() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("d").await.unwrap();
    db.create_collection("d", "c").await.unwrap();
    db.store_document(
        "d",
        "c/1.xml",
        v1::StoreMode::Create,
        b"<r><e n='2'/><e n='10'/></r>",
    )
    .await
    .unwrap();
    let index = v1::CreateRangeIndex {
        database: "d".into(),
        collection: "c".into(),
        name: "num".into(),
        target: "//e".into(),
        fields: vec![v1::RangeKeyField {
            expr: "@n".into(),
            r#type: v1::RangeKeyType::Integer.into(),
            collation: String::new(),
        }],
    };
    db.create_range_index(index.clone()).await.unwrap();
    let e = db.create_range_index(index.clone()).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0002"), "{e}");
    let listed = db.list_indexes("d", "c").await.unwrap();
    assert_eq!(
        listed[0].range,
        [v1::RangeIndexInfo {
            name: "num".into(),
            target: "//e".into(),
            fields: index.fields.clone(),
        }]
    );

    db.set_value_index("d", "c", false).await.unwrap();
    assert!(!db.list_indexes("d", "c").await.unwrap()[0].value_index);
    db.set_value_index("d", "c", true).await.unwrap();
    let c = &db.list_indexes("d", "c").await.unwrap()[0];
    assert!(c.value_index && !c.value_index_deferred, "{c:?}");

    db.drop_range_index("d", "c", "num").await.unwrap();
    assert!(db.list_indexes("d", "c").await.unwrap()[0].range.is_empty());
    let e = db.drop_range_index("d", "c", "num").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e}");
}

#[tokio::test]
async fn listing_databases_and_collections() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    db.create_database("arch").await.unwrap();
    db.create_collection("dict", "c").await.unwrap();
    db.create_collection("dict", "c/sub").await.unwrap();
    for name in ["c/2.xml", "c/1.xml"] {
        db.store_document("dict", name, v1::StoreMode::Create, b"<e/>")
            .await
            .unwrap();
    }

    let dbs = db.list_databases().await.unwrap();
    assert!(dbs.contains(&"dict".to_string()) && dbs.contains(&"arch".to_string()));
    assert!(dbs.windows(2).all(|w| w[0] < w[1]), "{dbs:?}");

    let top = db.list_collection("dict", "").await.unwrap();
    assert_eq!(top.collections, ["c"]);
    assert!(top.resources.is_empty());

    let c = db.list_collection("dict", "c").await.unwrap();
    assert_eq!(c.collections, ["c/sub"]);
    let names: Vec<&str> = c.resources.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["1.xml", "2.xml"]);
    assert!(
        c.resources
            .iter()
            .all(|r| r.kind() == v1::ResourceKind::Xml)
    );

    let e = db.list_collection("dict", "none").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e:?}");

    // A user sees only what they may read.
    db.create_user("ada", "ada's long password").await.unwrap();
    db.grant(
        &Holder::User("ada".into()),
        &Grant::collection(Privilege::Read, "dict", "c/sub"),
    )
    .await
    .unwrap();
    let mut ada = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap();
    assert_eq!(ada.list_databases().await.unwrap(), ["dict"]);
    let e = ada.list_collection("arch", "").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e:?}");
}

#[tokio::test]
async fn reading_the_server_log() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("logged").await.unwrap();
    let e = db.drop_database("missing").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e}");
    let (entries, last) = db.read_server_log(0, 0).await.unwrap();
    let seen: Vec<_> = entries
        .iter()
        .map(|e| (e.request(), e.database.as_str(), e.outcome()))
        .collect();
    use v1::{FrameType as T, ServerLogOutcome as O};
    assert_eq!(
        seen,
        [
            (T::AuthStart, "", O::Ok),
            (T::CreateDatabase, "logged", O::Ok),
            (T::DropDatabase, "missing", O::Error),
        ]
    );
    assert_eq!(last, entries[2].id);
    // Nothing new since: reading the log is not logged.
    assert!(db.read_server_log(last, 0).await.unwrap().0.is_empty());
}

#[tokio::test]
async fn queries_import_stored_schemas() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("arch").await.unwrap();
    db.create_collection("arch", "c").await.unwrap();
    db.store_document(
        "arch",
        "c/s.xsd",
        v1::StoreMode::Create,
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:e">
            <xs:element name="e" type="xs:integer"/></xs:schema>"#,
    )
    .await
    .unwrap();
    db.store_document(
        "arch",
        "c/d.xml",
        v1::StoreMode::Create,
        br#"<e xmlns="urn:e">41</e>"#,
    )
    .await
    .unwrap();
    // A relative location resolves against the context document.
    let r = db
        .query(
            &Query::new(
                "import schema namespace e = 'urn:e' at 's.xsd'; data((validate { . })/e:e) + 1",
            )
            .context("arch", "c/d.xml"),
        )
        .await
        .unwrap();
    assert_eq!(r.items[0].text(), "42");
    assert_eq!(r.items[0].type_name, "xs:integer");
    let e = db
        .query(&Query::new(
            "import schema namespace e = 'urn:e' at '/arch/c/none.xsd'; 1",
        ))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("err:XQST0059"));
}

#[tokio::test]
async fn validating_a_text_against_its_schema() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("arch").await.unwrap();
    db.create_collection("arch", "c").await.unwrap();
    db.store_document(
        "arch",
        "c/s.xsd",
        v1::StoreMode::Create,
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <xs:element name="e" type="xs:integer"/></xs:schema>"#,
    )
    .await
    .unwrap();
    let ok = db
        .validate("arch", "c/d.xml", b"<e>42</e>", "s.xsd")
        .await
        .unwrap();
    assert_eq!(ok.status, v1::ValidationStatus::Valid as i32, "{ok:?}");
    let bad = db
        .validate("arch", "c/d.xml", b"<e>x</e>", "s.xsd")
        .await
        .unwrap();
    assert_eq!(bad.status, v1::ValidationStatus::Invalid as i32);
    assert_eq!(bad.issues[0].path, "/e[1]");
    let none = db
        .validate("arch", "c/d.xml", b"<e>x</e>", "")
        .await
        .unwrap();
    assert_eq!(none.status, v1::ValidationStatus::NoSchema as i32);
    let e = db
        .validate("arch", "c/d.xml", b"<e>", "")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:DOC0001"), "{e}");
}

#[tokio::test]
async fn validating_against_schematron_and_a_dtd() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("arch").await.unwrap();
    db.create_collection("arch", "c").await.unwrap();
    db.store_document(
        "arch",
        "c/r.sch",
        v1::StoreMode::Create,
        br#"<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2">
            <pattern><rule context="e">
              <assert id="pos" test="number(.) gt 0">positive</assert>
              <report role="warning" test="number(.) gt 100">large</report>
            </rule></pattern></schema>"#,
    )
    .await
    .unwrap();
    db.store_binary_if(
        "arch",
        "c/e.dtd",
        v1::StoreMode::Create,
        b"<!ELEMENT e (#PCDATA)>",
        None,
    )
    .await
    .unwrap();
    let warned = db
        .validate(
            "arch",
            "c/d.xml",
            br#"<?xml-model href="r.sch"?><e>500</e>"#,
            "",
        )
        .await
        .unwrap();
    assert_eq!(warned.status(), v1::ValidationStatus::Valid, "{warned:?}");
    assert_eq!(warned.languages, [v1::SchemaLanguage::Schematron as i32]);
    assert_eq!(warned.issues[0].severity(), v1::ValidationSeverity::Warning);
    let bad = db
        .validate(
            "arch",
            "c/d.xml",
            br#"<?xml-model href="r.sch"?><e>0</e>"#,
            "",
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), v1::ValidationStatus::Invalid);
    assert_eq!(bad.issues[0].constraint, "pos");
    assert_eq!(bad.issues[0].path, "/e[1]");

    let dtd = db
        .validate(
            "arch",
            "c/d.xml",
            br#"<!DOCTYPE e SYSTEM "e.dtd"><e><x/></e>"#,
            "",
        )
        .await
        .unwrap();
    assert_eq!(dtd.status(), v1::ValidationStatus::Invalid, "{dtd:?}");
    assert_eq!(dtd.issues[0].language(), v1::SchemaLanguage::Dtd);
    assert_eq!(dtd.schemas, ["/arch/c/e.dtd"]);
}

#[tokio::test]
async fn plain_http_schemas_wait_for_the_users_agreement() {
    // tei-c.org is listed; nothing is downloaded in this test.
    let server = start_with(|e| {
        let sites = urdr_engine::SchemaSites::new(&urdr_engine::SchemaSitesConfig {
            hosts: vec!["tei-c.org".into()],
            ..Default::default()
        })
        .unwrap();
        let tls = urdr_server::schema_tls::RustlsSchemaTls::new(None).unwrap();
        e.with_schema_sites(sites, Arc::new(tls))
    })
    .await;
    let mut db = admin(&server).await;
    db.create_database("arch").await.unwrap();
    db.create_collection("arch", "c").await.unwrap();
    assert!(!db.allows_http_schemas());
    let text = br#"<?xml-model href="http://tei-c.org/t.rng" schematypens="http://relaxng.org/ns/structure/1.0"?><TEI/>"#;
    let r = db.validate("arch", "c/t.xml", text, "").await.unwrap();
    assert_eq!(r.status(), v1::ValidationStatus::NoSchema, "{r:?}");
    assert_eq!(r.http_schemas, ["http://tei-c.org/t.rng"]);
    let o = db
        .describe_schema("arch", "c/t.xml", text, "")
        .await
        .unwrap();
    assert_eq!(o.http_schemas, ["http://tei-c.org/t.rng"]);
    db.set_allow_http_schemas(true);
    assert!(db.allows_http_schemas());
}

#[tokio::test]
async fn describing_a_texts_schema() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("arch").await.unwrap();
    db.create_collection("arch", "c").await.unwrap();
    db.store_document(
        "arch",
        "c/s.xsd",
        v1::StoreMode::Create,
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
            <xs:element name="list"><xs:complexType><xs:sequence>
              <xs:element name="e" type="xs:integer" maxOccurs="unbounded"/>
            </xs:sequence></xs:complexType></xs:element></xs:schema>"#,
    )
    .await
    .unwrap();
    let o = db
        .describe_schema("arch", "c/d.xml", b"<list/>", "s.xsd")
        .await
        .unwrap();
    assert!(o.found, "{o:?}");
    assert_eq!(o.schemas, ["/arch/c/s.xsd"]);
    let names: Vec<&str> = o
        .elements
        .iter()
        .filter_map(|e| e.name.as_ref().map(|n| n.local.as_str()))
        .collect();
    assert_eq!(names, ["e", "list"]);
    let none = db
        .describe_schema("arch", "c/d.xml", b"<list/>", "")
        .await
        .unwrap();
    assert!(!none.found);
}

#[tokio::test]
async fn stores_and_retrieves_binary_resources() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    db.create_collection("dict", "q").await.unwrap();
    let upsert = v1::StoreMode::Upsert;
    // Larger than a frame, and not text.
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
    let first = db
        .store_binary_if("dict", "q/blob", upsert, &data, None)
        .await
        .unwrap();
    let got = db.retrieve("dict", "q/blob").await.unwrap();
    assert!(got.data == data, "the bytes came back changed");
    assert_eq!(got.version, first);
    assert_eq!(got.kind, v1::ResourceKind::Binary);
    let stale = db
        .store_binary_if("dict", "q/blob", upsert, b"x", Some("nope"))
        .await;
    assert!(matches!(stale, Err(ClientError::Server(e)) if e.is_version_conflict()));

    let query = b"//lemma ! string()";
    let mut tx = db.begin("dict").await.unwrap();
    tx.store_binary_if("q/l.xq", v1::StoreMode::Create, query, None)
        .await
        .unwrap();
    let seen = tx.retrieve("q/l.xq").await.unwrap();
    assert_eq!(seen.data, query);
    assert_eq!(seen.kind, v1::ResourceKind::Binary);
    tx.commit().await.unwrap();
    assert_eq!(db.retrieve_document("dict", "q/l.xq").await.unwrap(), query);

    db.store_document("dict", "q/d.xml", upsert, b"<d/>")
        .await
        .unwrap();
    let xml = db.retrieve("dict", "q/d.xml").await.unwrap();
    assert_eq!(xml.kind, v1::ResourceKind::Xml);
}

#[tokio::test]
async fn saves_only_if_unchanged() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    db.create_collection("dict", "c").await.unwrap();
    let upsert = v1::StoreMode::Upsert;
    let first = db
        .store_document("dict", "c/1.xml", upsert, b"<a>1</a>")
        .await
        .unwrap();
    assert!(!first.is_empty());
    let (data, read) = db
        .retrieve_document_versioned("dict", "c/1.xml")
        .await
        .unwrap();
    assert_eq!(data, b"<a>1</a>");
    assert_eq!(read, first);

    // A second connection saves meanwhile.
    let mut other = admin(&server).await;
    let theirs = other
        .store_document("dict", "c/1.xml", upsert, b"<a>theirs</a>")
        .await
        .unwrap();
    let stale = db
        .store_document_if("dict", "c/1.xml", upsert, b"<a>mine</a>", Some(&read))
        .await;
    match stale {
        Err(ClientError::Server(e)) => assert!(e.is_version_conflict(), "{e:?}"),
        other => panic!("expected a version conflict, got {other:?}"),
    }
    assert_eq!(
        db.retrieve_document("dict", "c/1.xml").await.unwrap(),
        b"<a>theirs</a>"
    );
    let mine = db
        .store_document_if("dict", "c/1.xml", upsert, b"<a>mine</a>", Some(&theirs))
        .await
        .unwrap();

    // Large documents travel in pieces; the check still holds.
    let big = format!("<r>{}</r>", "<x>všemír</x>".repeat(20_000));
    let stale = db
        .store_document_if("dict", "c/1.xml", upsert, big.as_bytes(), Some(&theirs))
        .await;
    assert!(matches!(stale, Err(ClientError::Server(e)) if e.code == "urdr:RES0004"));
    let mine = db
        .store_document_if("dict", "c/1.xml", upsert, big.as_bytes(), Some(&mine))
        .await
        .unwrap();

    let listing = db.list_collection("dict", "c").await.unwrap();
    assert_eq!(listing.resources[0].version, mine);

    let stale = db
        .delete_document_if("dict", "c/1.xml", Some(&theirs))
        .await;
    assert!(matches!(stale, Err(ClientError::Server(e)) if e.is_version_conflict()));
    db.delete_document_if("dict", "c/1.xml", Some(&mine))
        .await
        .unwrap();
}

#[tokio::test]
async fn stylesheets_run_on_the_server() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    db.create_collection("dict", "c").await.unwrap();
    db.store_document(
        "dict",
        "c/1.xml",
        v1::StoreMode::Create,
        b"<r><e>a</e><e>b</e></r>",
    )
    .await
    .unwrap();
    let sheet = br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
        <xsl:param name="sep" select="','"/>
        <xsl:output method="text"/>
        <xsl:template match="/">
          <xsl:value-of select="string-join(//e, $sep)"/>
          <xsl:result-document href="count.txt" method="text"><xsl:value-of select="count(//e)"/></xsl:result-document>
        </xsl:template>
      </xsl:stylesheet>"#;
    db.store_document("dict", "c/s.xsl", v1::StoreMode::Create, sheet)
        .await
        .unwrap();

    let stored = Transform::stored("dict", "c/s.xsl")
        .source("dict", "c/1.xml")
        .param("sep", vec![v1::value_item::Kind::String("+".into())]);
    let results = db.transform(&stored).await.unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].text(), "a+b");
    assert_eq!(results[0].media_type, "text/plain");
    assert_eq!(
        (results[1].href.as_str(), results[1].text().as_str()),
        ("count.txt", "2")
    );

    // A stylesheet sent with the request, over a sent source.
    let sent = Transform::sent("dict", "c/draft.xsl", sheet).source_text(b"<r><e>x</e></r>");
    assert_eq!(db.transform(&sent).await.unwrap()[0].text(), "x");
}

#[tokio::test]
async fn transform_returns_messages_also_when_it_fails() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let sheet = br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
        <xsl:template name="xsl:initial-template">
          <xsl:message>looking at <b>water</b></xsl:message>
          <xsl:assert test="false()">no senses</xsl:assert>
          <r/>
        </xsl:template>
      </xsl:stylesheet>"#;
    let t = Transform::sent("dict", "m.xsl", sheet);
    let mut messages = Vec::new();
    let results = db.transform_with_messages(&t, &mut messages).await.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(messages, ["looking at <b>water</b>"]);

    let mut messages = Vec::new();
    let e = db
        .transform_with_messages(&t.assertions(true), &mut messages)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("XTMM9001"), "{e}");
    assert_eq!(messages, ["looking at <b>water</b>", "no senses"]);
}

#[tokio::test]
async fn a_request_may_ask_for_fewer_threads() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    // A query and a stylesheet with a loop long enough to be handed to
    // other threads: the same result for every number asked for
    // (protocol 1.16).
    let rows = "declare function local:r($s) { for $x in $s return <r n='{$x}'>{ sum(for $i in 1 to 40 return $i * $x) }</r> }; let $r := local:r(1 to 3000) return (count($r), string($r[3000]), every $i in 2 to 3000 satisfies $r[$i - 1] << $r[$i])";
    let texts = |r: urdr_client::QueryResult| -> Vec<String> {
        r.items.iter().map(urdr_client::Item::text).collect()
    };
    let whole = texts(db.query(&Query::new(rows)).await.unwrap());
    assert_eq!(whole, ["3000", "2460000", "true"]);
    for cores in [1, 2, 1000] {
        let asked = db.query(&Query::new(rows).cores(cores)).await.unwrap();
        assert_eq!(texts(asked), whole, "{cores} threads");
    }
    let sheet = br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
        <xsl:output method="text"/>
        <xsl:template name="xsl:initial-template">
          <xsl:variable name="rows" as="element()*">
            <xsl:for-each select="1 to 3000"><r n="{.}"><xsl:value-of select="sum(for $i in 1 to 40 return $i * .)"/></r></xsl:for-each>
          </xsl:variable>
          <xsl:value-of select="count($rows), $rows[3000], every $i in 2 to 3000 satisfies $rows[$i - 1] &lt;&lt; $rows[$i]"/>
        </xsl:template>
      </xsl:stylesheet>"#;
    let t = Transform::sent("dict", "rows.xsl", sheet);
    let whole = db.transform(&t).await.unwrap()[0].text();
    assert_eq!(whole, "3000 2460000 true");
    for cores in [1, 2, 1000] {
        let asked = db.transform(&t.clone().cores(cores)).await.unwrap()[0].text();
        assert_eq!(asked, whole, "{cores} threads");
    }
}

#[tokio::test]
async fn transactions_commit_roll_back_and_conflict() {
    let server = start().await;
    let mut db = admin(&server).await;
    let mut other = admin(&server).await;
    db.create_database("dict").await.unwrap();
    db.create_collection("dict", "c").await.unwrap();
    db.store_document("dict", "c/a.xml", v1::StoreMode::Create, b"<a/>")
        .await
        .unwrap();
    let changed = db
        .query(&Query::new("insert node <b/> into doc('dict/c/a.xml')/a"))
        .await
        .unwrap();
    assert_eq!(changed.documents_changed, 1);

    // Steps see each other; others see nothing until the commit.
    let mut tx = db.begin("dict").await.unwrap();
    assert_ne!(tx.id(), 0);
    assert_eq!(tx.database(), "dict");
    tx.store_document("c/new.xml", v1::StoreMode::Create, b"<n/>")
        .await
        .unwrap();
    let r = tx
        .query(&Query::new("delete node doc('dict/c/a.xml')/a/b"))
        .await
        .unwrap();
    assert_eq!(r.documents_changed, 1);
    assert_eq!(tx.retrieve_document("c/a.xml").await.unwrap(), b"<a/>");
    let e = other
        .retrieve_document("dict", "c/new.xml")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"));
    tx.commit().await.unwrap();
    assert_eq!(
        other.retrieve_document("dict", "c/new.xml").await.unwrap(),
        b"<n/>"
    );
    assert_eq!(
        other.retrieve_document("dict", "c/a.xml").await.unwrap(),
        b"<a/>"
    );

    // Rollback leaves nothing.
    let mut tx = db.begin("dict").await.unwrap();
    tx.delete_document("c/new.xml").await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(
        db.retrieve_document("dict", "c/new.xml").await.unwrap(),
        b"<n/>"
    );

    // The second writer of a document gets a write conflict, which rolls
    // its transaction back; the id picks a transaction up again.
    let mut first = db.begin("dict").await.unwrap();
    first
        .store_document("c/a.xml", v1::StoreMode::Upsert, b"<one/>")
        .await
        .unwrap();
    let first_id = first.id();
    let mut second = other.begin("dict").await.unwrap();
    let e = second
        .store_document("c/a.xml", v1::StoreMode::Upsert, b"<two/>")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:TXN0001"));
    let e = second.commit().await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:TXN0003"));
    db.transaction(first_id, "dict").commit().await.unwrap();
    assert_eq!(
        other.retrieve_document("dict", "c/a.xml").await.unwrap(),
        b"<one/>"
    );
}

#[tokio::test]
async fn login_tokens() {
    let server = start().await;
    let mut db = admin(&server).await;
    let token = db.create_token().await.unwrap();
    assert_eq!(token.expires_in_seconds, 3600);

    // A token logs in without the password, and renews itself.
    let mut again = Client::connect(&ConnectOptions {
        token: Some(token.token.clone()),
        ..options(&server, "admin", "")
    })
    .await
    .unwrap();
    assert_eq!(again.user(), "admin");
    let fresh = again.create_token().await.unwrap();
    again.revoke_token(&token.token).await.unwrap();
    again.revoke_token(&token.token).await.unwrap();

    let e = Client::connect(&ConnectOptions {
        token: Some(token.token),
        ..options(&server, "admin", "")
    })
    .await
    .map(drop)
    .expect_err("a revoked token logs in no more");
    assert!(e.to_string().contains("AUTH0001"), "{e}");
    db.revoke_token(&fresh.token).await.unwrap();
}

#[tokio::test]
async fn backups_are_made_listed_restored_and_deleted() {
    let backups = tempfile::tempdir().unwrap();
    let folder = backups.path().join("backups");
    let server = start_with(move |e| e.with_backups(folder).unwrap()).await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    db.create_collection("dict", "c").await.unwrap();
    db.store_document("dict", "c/a.xml", v1::StoreMode::Create, b"<a>1</a>")
        .await
        .unwrap();

    let made = db.backup_database("dict").await.unwrap();
    assert_eq!(made.database, "dict");
    assert!(!made.id.is_empty());
    assert!(made.records > 0 && made.bytes > 0, "{made:?}");
    assert_eq!(
        db.list_backups("").await.unwrap(),
        std::slice::from_ref(&made)
    );
    assert_eq!(
        db.list_backups("dict").await.unwrap(),
        std::slice::from_ref(&made)
    );
    assert!(db.list_backups("other").await.unwrap().is_empty());

    // A restore makes a new database; it never replaces one.
    let e = db
        .restore_database("dict", &made.id, "dict")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0002"), "{e}");
    db.restore_database("dict", &made.id, "copy").await.unwrap();
    assert_eq!(
        db.retrieve_document("copy", "c/a.xml").await.unwrap(),
        b"<a>1</a>"
    );

    db.delete_backup("dict", &made.id).await.unwrap();
    assert!(db.list_backups("").await.unwrap().is_empty());
    let e = db.delete_backup("dict", &made.id).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e}");
    let e = db.backup_database("missing").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e}");
}

#[tokio::test]
async fn a_backup_downloads_and_uploads_to_another_server() {
    let backups = tempfile::tempdir().unwrap();
    let (here, there) = (backups.path().join("here"), backups.path().join("there"));
    let server = start_with(move |e| e.with_backups(here).unwrap()).await;
    let other = start_with(move |e| e.with_backups(there).unwrap()).await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    db.create_collection("dict", "c").await.unwrap();
    // Large enough for many pieces, several in flight at once.
    let big: String = (0..120_000)
        .map(|n| format!("<w n=\"{n}\">word</w>"))
        .collect();
    let big = format!("<r>{big}</r>");
    db.store_document("dict", "c/big.xml", v1::StoreMode::Create, big.as_bytes())
        .await
        .unwrap();
    db.store_document("dict", "c/a.xml", v1::StoreMode::Create, b"<a>1</a>")
        .await
        .unwrap();
    let made = db.backup_database("dict").await.unwrap();

    let files = db.backup_files("dict", &made.id).await.unwrap();
    assert!(files.iter().any(|f| f.path == "backup.json"), "{files:?}");
    let total: u64 = files.iter().map(|f| f.size).sum();
    assert!(total > 8 * u64::from(urdr_client::BACKUP_PIECE), "{total}");

    let folder = backups.path().join("copy");
    let got = db.download_backup("dict", &made.id, &folder).await.unwrap();
    assert_eq!((got.files, got.bytes), (files.len(), total));
    let first = db
        .read_backup_file("dict", &made.id, "backup.json", 0, 1 << 20)
        .await
        .unwrap();
    assert_eq!(std::fs::read(folder.join("backup.json")).unwrap(), first);
    // A folder that is not empty is not written into.
    let e = db
        .download_backup("dict", &made.id, &folder)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("not empty"), "{e}");

    let mut far = admin(&other).await;
    let uploaded = far.upload_backup(&folder, "dict").await.unwrap();
    assert_eq!(uploaded.id, made.id);
    assert_eq!(uploaded.records, made.records);
    assert_eq!(
        far.list_backups("").await.unwrap(),
        std::slice::from_ref(&uploaded)
    );
    far.restore_database("dict", &uploaded.id, "dict")
        .await
        .unwrap();
    assert_eq!(
        far.retrieve_document("dict", "c/big.xml").await.unwrap(),
        big.as_bytes()
    );

    // A folder that holds no backup leaves nothing behind.
    std::fs::write(folder.join("backup.json"), b"not json").unwrap();
    let e = far.upload_backup(&folder, "dict").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0003"), "{e}");
    std::fs::write(folder.join("extra.txt"), b"x").unwrap();
    let e = far.upload_backup(&folder, "dict").await.unwrap_err();
    assert!(e.to_string().contains("no part of a backup"), "{e}");
    assert_eq!(far.list_backups("").await.unwrap(), [uploaded]);

    // Only administrators copy backups.
    db.create_user("ed", "a long password").await.unwrap();
    let mut ed = Client::connect(&options(&server, "ed", "a long password"))
        .await
        .unwrap();
    let e = ed.backup_files("dict", &made.id).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
    let e = ed.start_backup_upload("dict").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
    let e = ed
        .download_backup("dict", &made.id, &backups.path().join("ed"))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
}

#[tokio::test]
async fn without_a_backups_folder_nothing_is_backed_up() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let e = db.backup_database("dict").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:NIMP0001"), "{e}");
}

#[tokio::test]
async fn reading_the_metrics() {
    let server = start().await;
    let mut db = admin(&server).await;
    db.create_database("dict").await.unwrap();
    let m = db.read_metrics().await.unwrap();
    assert!(!m.server_version.is_empty());
    let created = m
        .requests
        .iter()
        .find(|r| r.request() == v1::FrameType::CreateDatabase)
        .expect("CreateDatabase counted");
    assert_eq!((created.ok, created.error), (1, 0));
    assert_eq!(created.buckets.len(), m.bucket_bounds_seconds.len() + 1);
    let ratatoskr = m
        .connections
        .iter()
        .find(|c| c.transport == "ratatoskr")
        .expect("Ratatoskr connections counted");
    assert_eq!(ratatoskr.open, 1);

    // Only administrators.
    db.create_user("ada", "ada's long password").await.unwrap();
    let mut ada = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap();
    let e = ada.read_metrics().await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
}

#[tokio::test]
async fn administrators_edit_the_schema_sites() {
    let server = start().await;
    let mut db = admin(&server).await;
    let state = db.list_schemas().await.unwrap();
    assert!(state.added_sites.is_empty() && state.copies.is_empty());

    let state = db.add_schema_site("tei-c.org").await.unwrap();
    assert_eq!(state.added_sites, ["tei-c.org"]);
    let e = db.add_schema_site("a*b").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0003"), "{e}");
    // Nothing downloaded yet: refreshing every copy refreshes none, and a
    // copy that is not there cannot be forgotten.
    assert!(db.refresh_schemas(&[]).await.unwrap().copies.is_empty());
    let e = db
        .forget_schemas(&["https://tei-c.org/none.rng".into()])
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e}");

    // Anyone may list; only administrators change.
    db.create_user("ada", "ada's long password").await.unwrap();
    let mut ada = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap();
    assert_eq!(ada.list_schemas().await.unwrap().added_sites, ["tei-c.org"]);
    let e = ada.remove_schema_site("tei-c.org").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
    let e = ada.refresh_schemas(&[]).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");

    let state = db.remove_schema_site("tei-c.org").await.unwrap();
    assert!(state.added_sites.is_empty());
    let e = db.remove_schema_site("tei-c.org").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e}");
}

#[tokio::test]
async fn administrators_set_the_threads_one_query_may_use() {
    let server = start().await;
    let mut db = admin(&server).await;
    let first = db.limits().await.unwrap();
    assert_eq!(first.query_cores, first.default_query_cores);
    assert_eq!(
        (first.configured_query_cores, first.kept_query_cores),
        (0, 0)
    );
    assert_eq!(first.most_query_cores, 64);

    let set = db.set_query_cores(2).await.unwrap();
    assert_eq!((set.query_cores, set.kept_query_cores), (2, 2));
    assert_eq!(db.limits().await.unwrap(), set);
    let e = db.set_query_cores(65).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0003"), "{e}");
    let e = db.set_query_cores(0).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0003"), "{e}");

    // Anyone else neither reads nor sets it.
    db.create_user("ada", "ada's long password").await.unwrap();
    let mut ada = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap();
    let e = ada.limits().await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
    let e = ada.set_query_cores(1).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
    let e = ada.forget_query_cores().await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");

    assert_eq!(db.forget_query_cores().await.unwrap(), first);

    // The configuration's number holds, and none is set over it.
    let limits = urdr_engine::QueryLimits {
        cores: std::num::NonZeroUsize::new(3),
        ..urdr_engine::QueryLimits::default()
    };
    let server = start_with(|e| e.with_limits(limits)).await;
    let mut db = admin(&server).await;
    let state = db.limits().await.unwrap();
    assert_eq!((state.query_cores, state.configured_query_cores), (3, 3));
    let e = db.set_query_cores(2).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");
}

#[tokio::test]
async fn administrators_open_folders_and_hosts() {
    let roots = tempfile::tempdir().unwrap();
    let root = roots.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("editions/letters")).unwrap();
    let sandbox = urdr_engine::Sandbox::new(
        &urdr_engine::SandboxConfig {
            folder_roots: vec![root.join("editions")],
            hosts: vec!["www.tei-c.org".into()],
            ..urdr_engine::SandboxConfig::default()
        },
        &[],
    )
    .unwrap();
    let server = start_with(|e| e.with_sandbox(sandbox)).await;
    let mut db = admin(&server).await;
    let letters = root.join("editions/letters");
    let letters = letters.to_str().unwrap();

    let state = db.list_sandbox().await.unwrap();
    assert_eq!(state.fixed_hosts, ["www.tei-c.org"]);
    assert_eq!(state.folder_roots.len(), 1);
    let state = db.open_folder(letters, true).await.unwrap();
    assert_eq!(
        state.added_folders,
        [v1::OpenFolder {
            path: letters.into(),
            writable: true,
        }]
    );
    let state = db.open_host("*.example.org").await.unwrap();
    assert_eq!(state.added_hosts, ["*.example.org"]);
    let outside = root.to_str().unwrap();
    let e = db.open_folder(outside, false).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0003"), "{e}");
    let e = db.close_host("www.tei-c.org").await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");

    // A user without grants sees nothing and changes nothing.
    db.create_user("ada", "ada's long password").await.unwrap();
    let mut ada = Client::connect(&options(&server, "ada", "ada's long password"))
        .await
        .unwrap();
    assert_eq!(
        ada.list_sandbox().await.unwrap(),
        v1::SandboxState::default()
    );
    let e = ada.close_folder(letters).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:PERM0001"), "{e}");

    let state = db.close_folder(letters).await.unwrap();
    assert!(state.added_folders.is_empty());
    let state = db.close_host("*.example.org").await.unwrap();
    assert!(state.added_hosts.is_empty());
}

#[tokio::test]
async fn queries_choose_their_language_and_serialization() {
    let server = start().await;
    let mut db = admin(&server).await;
    // XPath has no element constructors; the same text is fine as XQuery.
    let text = "count(<a/>)";
    let r = db.query(&Query::new(text)).await.unwrap();
    assert_eq!(r.items[0].text(), "1");
    let e = db
        .query(&Query::new(text).language(v1::QueryLanguage::Xpath))
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::Server(_)), "{e:?}");
    let r = db
        .query(
            &Query::new("1 + 2")
                .language(v1::QueryLanguage::Xpath)
                .language_version("3.1"),
        )
        .await
        .unwrap();
    assert_eq!(r.items[0].text(), "3");
    // Serialization parameters reach the serializer and win over the prolog.
    let text = "declare namespace output = 'http://www.w3.org/2010/xslt-xquery-serialization'; \
        declare option output:indent 'yes'; <a><b/></a>";
    let r = db.query(&Query::new(text)).await.unwrap();
    assert!(r.items[0].text().contains('\n'), "{}", r.items[0].text());
    let r = db
        .query(&Query::new(text).parameter("indent", "no"))
        .await
        .unwrap();
    assert_eq!(r.items[0].text(), "<a><b/></a>");
    let r = db
        .query(
            &Query::new("<a/>")
                .output(v1::OutputMethod::Xml)
                .parameter("omit-xml-declaration", "no"),
        )
        .await
        .unwrap();
    assert!(
        r.items[0].text().starts_with("<?xml"),
        "{}",
        r.items[0].text()
    );
}

#[tokio::test]
async fn query_streams_hand_out_items_and_cancel() {
    let server = start().await;
    let mut db = admin(&server).await;

    // Items one at a time, then the figures of ResultEnd.
    let mut s = db.query_stream(&Query::new("1 to 3")).await.unwrap();
    assert_eq!(s.elapsed_micros(), None);
    let mut texts = Vec::new();
    while let Some(item) = s.next().await.unwrap() {
        texts.push(item.text());
    }
    assert_eq!(texts, ["1", "2", "3"]);
    assert!(s.elapsed_micros().is_some());
    assert_eq!(s.documents_changed(), Some(0));
    // Cancelling a query that ended does nothing.
    assert!(!s.cancel().await.unwrap());
    drop(s);

    // An item larger than a frame arrives in pieces and is handed out whole.
    let big = "string-join((1 to 60000) ! 'ab')";
    let mut s = db.query_stream(&Query::new(big)).await.unwrap();
    let item = s.next().await.unwrap().unwrap();
    assert_eq!(item.data.len(), 120_000);
    assert!(s.next().await.unwrap().is_none());
    drop(s);

    // A long query stops when cancelled, and the connection goes on.
    let long = "count((1 to 2000000000)[. mod 7 = 3])";
    let mut s = db.query_stream(&Query::new(long)).await.unwrap();
    assert!(s.cancel().await.unwrap());
    assert!(s.next().await.unwrap().is_none());
    drop(s);
    let r = db.query(&Query::new("1 + 1")).await.unwrap();
    assert_eq!(r.items[0].text(), "2");

    // A stream dropped while its query runs cancels it with the next
    // request, and what the server still sends for it is skipped.
    let s = db.query_stream(&Query::new(long)).await.unwrap();
    drop(s);
    let r = db.query(&Query::new("2 + 2")).await.unwrap();
    assert_eq!(r.items[0].text(), "4");

    // An error ends the stream.
    let mut s = db.query_stream(&Query::new("1 div 0")).await.unwrap();
    let e = s.next().await.unwrap_err();
    assert!(
        matches!(&e, ClientError::Server(e) if e.code == "err:FOAR0001"),
        "{e:?}"
    );
    assert!(s.next().await.unwrap().is_none());
    drop(s);

    // Streams work in a transaction too.
    db.create_database("s").await.unwrap();
    let mut t = db.begin("s").await.unwrap();
    let mut s = t.query_stream(&Query::new("(4, 5)")).await.unwrap();
    assert_eq!(s.next().await.unwrap().unwrap().text(), "4");
    assert_eq!(s.next().await.unwrap().unwrap().text(), "5");
    assert!(s.next().await.unwrap().is_none());
    drop(s);
    // A cancelled step changes nothing, and the transaction stays open.
    let mut s = t.query_stream(&Query::new(long)).await.unwrap();
    assert!(s.cancel().await.unwrap());
    drop(s);
    assert_eq!(
        t.query(&Query::new("6")).await.unwrap().items[0].text(),
        "6"
    );
    t.commit().await.unwrap();
}

/// Every collection of `database` with its resources: path, kind and
/// bytes, as the server has them.
async fn everything(db: &mut Client, database: &str) -> Vec<(String, Option<(i32, Vec<u8>)>)> {
    let mut out = Vec::new();
    let mut pending = vec![String::new()];
    while let Some(c) = pending.pop() {
        let listing = db.list_collection(database, &c).await.unwrap();
        for r in &listing.resources {
            let path = format!("{c}/{}", r.name);
            let got = db.retrieve(database, &path).await.unwrap();
            out.push((path, Some((got.kind as i32, got.data))));
        }
        for sub in listing.collections {
            out.push((sub.clone(), None));
            pending.push(sub);
        }
    }
    out.sort();
    out
}

/// A database with what an export must keep: nested and empty
/// collections, the markup choices of invariant 21, an XML document
/// without an `.xml` ending, binary resources, and names that files
/// cannot hold as they are.
async fn edition(db: &mut Client) {
    db.create_database("ed").await.unwrap();
    for c in ["letters", "letters/1750", "empty", "a:b"] {
        db.create_collection("ed", c).await.unwrap();
    }
    let docs = [
        (
            "letters/1.xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE TEI [<!ENTITY eacute \"\u{e9}\">]>\n\
             <?xml-model href=\"tei.rng\"?>\n<TEI xmlns=\"http://www.tei-c.org/ns/1.0\">\
             <!-- a note --><p>caf&eacute; <![CDATA[<raw>]]>  two  spaces</p></TEI>",
        ),
        ("letters/1750/Dopis 12.xml", "<letter>vše</letter>"),
        ("letters/entry1", "<entry>no ending</entry>"),
        ("letters/a:b?.xml", "<odd/>"),
        ("letters/.hidden.xml", "<hidden/>"),
        ("letters/con.xml", "<device/>"),
        ("letters/100%.xml", "<percent/>"),
        ("a:b/urdr-export.json", "<not-a-manifest/>"),
    ];
    for (path, xml) in docs {
        db.store_document("ed", path, v1::StoreMode::Create, xml.as_bytes())
            .await
            .unwrap();
    }
    for (path, bytes) in [
        ("letters/scan", &b"\x89PNG\r\n\x1a\n\0\x01"[..]),
        ("letters/count.xq", b"count(collection())"),
    ] {
        db.store_binary_if("ed", path, v1::StoreMode::Create, bytes, None)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn an_export_imports_back_the_same_database() {
    let server = start().await;
    let mut db = admin(&server).await;
    edition(&mut db).await;
    let out = tempfile::tempdir().unwrap();
    let folder = out.path().join("ed-export");
    let report = db.export("ed", "", &folder).await.unwrap();
    assert!(report.one_moment);
    assert_eq!((report.documents, report.binaries), (8, 2));
    // letters, letters/1750, empty and a:b.
    assert_eq!(report.collections, 4);
    assert!(report.missed.is_empty());

    // Plain files: the bytes as stored, names files can hold.
    assert_eq!(
        std::fs::read(folder.join("letters/1750/Dopis 12.xml")).unwrap(),
        "<letter>vše</letter>".as_bytes()
    );
    let tei = std::fs::read_to_string(folder.join("letters/1.xml")).unwrap();
    for kept in [
        "&eacute;",
        "<![CDATA[<raw>]]>",
        "<!-- a note -->",
        "<?xml-model",
        "two  spaces",
    ] {
        assert!(tei.contains(kept), "{kept} in {tei}");
    }
    for file in [
        "letters/a%3Ab%3F.xml",
        "letters/%2Ehidden.xml",
        "letters/%63on.xml",
        "letters/100%25.xml",
        "a%3Ab/urdr-export.json",
        "letters/scan",
        "empty",
    ] {
        assert!(folder.join(file).exists(), "{file}");
    }
    assert!(
        report
            .renamed
            .contains(&("letters/con.xml".into(), "letters/%63on.xml".into()))
    );
    let manifest = urdr_client::read_manifest(&folder).unwrap().unwrap();
    assert_eq!(manifest.database, "ed");
    assert_eq!(manifest.resources.len(), 10);
    assert!(!folder.join("urdr-export.json.part").exists());

    // Imported into a new database, it is the same, names and kinds too.
    db.create_database("copy").await.unwrap();
    let back = db.import(&folder, "copy", "").await.unwrap();
    assert!(back.failed.is_empty(), "{:?}", back.failed);
    assert_eq!((back.stored, back.collections), (10, 4));
    assert_eq!(
        everything(&mut db, "ed").await,
        everything(&mut db, "copy").await
    );

    // A bulk import at the top level builds the indexes at its end too.
    db.create_database("bulk").await.unwrap();
    let options = ImportOptions {
        bulk: Bulk::Always,
        ..ImportOptions::default()
    };
    let bulk = db.import_with(&folder, "bulk", "", options).await.unwrap();
    assert!(bulk.bulk && !bulk.build_left_to_server);
    assert_eq!(
        everything(&mut db, "ed").await,
        everything(&mut db, "bulk").await
    );
    let indexes = db.list_indexes("bulk", "").await.unwrap();
    assert!(
        indexes.iter().all(|c| !c.value_index_deferred),
        "{indexes:?}"
    );
}

/// Declares on the edition of [`edition`] a full-text index, a range
/// index and a value index turned off.
async fn edition_indexes(db: &mut Client) {
    db.create_fulltext_index(v1::CreateFullTextIndex {
        database: "ed".into(),
        collection: "letters".into(),
        name: "words".into(),
        units: vec!["//p".into(), "//letter".into()],
        skip: vec!["note".into()],
        language: "cs".into(),
        ..v1::CreateFullTextIndex::default()
    })
    .await
    .unwrap();
    db.create_range_index(v1::CreateRangeIndex {
        database: "ed".into(),
        collection: "letters/1750".into(),
        name: "text".into(),
        target: "//letter".into(),
        fields: vec![v1::RangeKeyField {
            expr: ".".into(),
            r#type: v1::RangeKeyType::String.into(),
            collation: "http://www.w3.org/2013/collation/UCA?lang=cs".into(),
        }],
    })
    .await
    .unwrap();
    db.set_value_index("ed", "empty", false).await.unwrap();
}

/// The index settings of `database`, without what a build in progress
/// shows.
async fn index_settings(db: &mut Client, database: &str) -> Vec<v1::CollectionIndexes> {
    let mut all = db.list_indexes(database, "").await.unwrap();
    for c in &mut all {
        c.value_index_deferred = false;
    }
    all
}

#[tokio::test]
async fn an_export_keeps_its_index_settings() {
    let server = start().await;
    let mut db = admin(&server).await;
    edition(&mut db).await;
    edition_indexes(&mut db).await;
    let out = tempfile::tempdir().unwrap();
    let folder = out.path().join("ed-export");
    let report = db.export("ed", "", &folder).await.unwrap();
    assert_eq!(report.indexes, 2);
    let manifest = urdr_client::read_manifest(&folder).unwrap().unwrap();
    let listed: Vec<_> = manifest
        .indexes
        .iter()
        .map(|i| (i.collection.as_str(), i.value_index))
        .collect();
    assert_eq!(
        listed,
        [("empty", false), ("letters", true), ("letters/1750", true)]
    );

    // Imported into a new database, the indexes are declared again, and
    // built for the documents.
    db.create_database("copy").await.unwrap();
    let back = db.import(&folder, "copy", "").await.unwrap();
    assert!(back.failed.is_empty(), "{:?}", back.failed);
    assert_eq!(back.indexes, 2);
    assert_eq!(
        index_settings(&mut db, "ed").await,
        index_settings(&mut db, "copy").await
    );
    let hits = db
        .query(&Query::new(
            "count(ft:search(collection('copy/letters')//letter, 'vše'))",
        ))
        .await
        .unwrap();
    assert_eq!(hits.items[0].text(), "1");

    // Imported again, the indexes it has, declared the same, are kept.
    let again = db.import(&folder, "copy", "").await.unwrap();
    assert!(again.failed.is_empty(), "{:?}", again.failed);
    assert_eq!(again.indexes, 0);

    // One of the same name declared otherwise stops the import before
    // anything is stored.
    db.create_database("clash").await.unwrap();
    db.create_collection("clash", "letters").await.unwrap();
    db.create_fulltext_index(v1::CreateFullTextIndex {
        database: "clash".into(),
        collection: "letters".into(),
        name: "words".into(),
        units: vec!["//head".into()],
        ..v1::CreateFullTextIndex::default()
    })
    .await
    .unwrap();
    let e = db.import(&folder, "clash", "").await.unwrap_err();
    assert!(e.to_string().contains("declared otherwise"), "{e}");
    assert!(e.to_string().contains("\"words\""), "{e}");
    let left = db.list_collection("clash", "").await.unwrap();
    assert_eq!(left.collections, ["letters"]);
    assert!(
        db.list_collection("clash", "letters")
            .await
            .unwrap()
            .resources
            .is_empty()
    );
    // Without the index settings, the import goes ahead.
    let options = ImportOptions {
        skip_indexes: true,
        ..ImportOptions::default()
    };
    let plain = db.import_with(&folder, "clash", "", options).await.unwrap();
    assert!(plain.failed.is_empty(), "{:?}", plain.failed);
    assert_eq!((plain.stored, plain.indexes), (10, 0));
    let clash = index_settings(&mut db, "clash").await;
    assert!(
        clash.iter().all(|c| c.value_index && c.range.is_empty()),
        "{clash:?}"
    );

    // One collection's export keeps its own indexes, and those inside it.
    let part = out.path().join("letters");
    let report = db.export("ed", "letters", &part).await.unwrap();
    assert_eq!(report.indexes, 2);
    let back = db.import(&part, "copy", "restored").await.unwrap();
    assert_eq!(back.indexes, 2, "{:?}", back.failed);
    let restored = db.list_indexes("copy", "restored").await.unwrap();
    assert_eq!(restored[0].full_text[0].name, "words");
    let inner = db.list_indexes("copy", "restored/1750").await.unwrap();
    assert_eq!(inner[0].range[0].name, "text");
}

#[tokio::test]
async fn a_collection_exports_and_imports_on_its_own() {
    let server = start().await;
    let mut db = admin(&server).await;
    edition(&mut db).await;
    let out = tempfile::tempdir().unwrap();
    let report = db.export("ed", "a:b", out.path()).await.unwrap();
    assert_eq!((report.documents, report.collections), (1, 0));
    // A document named like the manifest keeps the manifest's name free.
    assert!(out.path().join("%75rdr-export.json").exists());
    let manifest = urdr_client::read_manifest(out.path()).unwrap().unwrap();
    assert_eq!(manifest.collection, "a:b");
    let back = db.import(out.path(), "ed", "restored").await.unwrap();
    assert_eq!(back.stored, 1);
    assert_eq!(
        db.retrieve_document("ed", "restored/urdr-export.json")
            .await
            .unwrap(),
        b"<not-a-manifest/>"
    );
    // The top level of a database holds no documents.
    let flat = db.import(out.path(), "ed", "").await.unwrap();
    assert_eq!(flat.stored, 0);
    assert_eq!(flat.failed.len(), 1);
}

#[tokio::test]
async fn an_export_needs_an_empty_folder_and_a_readable_collection() {
    let server = start().await;
    let mut db = admin(&server).await;
    edition(&mut db).await;
    let out = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("mine.txt"), "keep me").unwrap();
    let e = db.export("ed", "", out.path()).await.unwrap_err();
    assert!(e.to_string().contains("not empty"), "{e}");
    assert_eq!(
        std::fs::read(out.path().join("mine.txt")).unwrap(),
        b"keep me"
    );
    let fresh = out.path().join("new");
    let e = db.export("ed", "missing", &fresh).await.unwrap_err();
    assert_eq!(e.code(), Some("urdr:RES0001"), "{e:?}");
    // A failed export writes no manifest, so it never passes for a
    // finished one.
    assert!(!fresh.join("urdr-export.json").exists());
    // The transaction is over: the database can be compacted.
    db.compact_database("ed").await.unwrap();
}

#[tokio::test]
async fn a_transaction_lists_what_it_sees() {
    let server = start().await;
    let mut db = admin(&server).await;
    let mut other = admin(&server).await;
    db.create_database("d").await.unwrap();
    db.create_collection("d", "c").await.unwrap();
    db.store_document("d", "c/a.xml", v1::StoreMode::Create, b"<a/>")
        .await
        .unwrap();
    let mut tx = db.begin("d").await.unwrap();
    other
        .store_document("d", "c/b.xml", v1::StoreMode::Create, b"<b/>")
        .await
        .unwrap();
    other.create_collection("d", "later").await.unwrap();
    tx.store_document("c/mine.xml", v1::StoreMode::Create, b"<m/>")
        .await
        .unwrap();
    let names = |l: urdr_client::Listing| -> Vec<String> {
        l.resources.into_iter().map(|r| r.name).collect()
    };
    assert_eq!(
        names(tx.list_collection("c").await.unwrap()),
        ["a.xml", "mine.xml"]
    );
    assert_eq!(tx.list_collection("").await.unwrap().collections, ["c"]);
    tx.rollback().await.unwrap();
    assert_eq!(
        names(db.list_collection("d", "c").await.unwrap()),
        ["a.xml", "b.xml"]
    );
}

#[tokio::test]
async fn a_query_over_the_servers_memory_budget_says_the_server_is_busy() {
    let server = start_with(|e| e.with_query_memory_budget(Some(256 << 10))).await;
    let mut db = admin(&server).await;
    let e = db
        .query(&Query::new(
            "count(reverse(for $i in 1 to 200000 return string($i)))",
        ))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:LIMT0005"));
    let ClientError::Server(e) = e else { panic!() };
    assert!(e.is_server_busy(), "{e:?}");
    assert!(!e.fatal);
    // The connection stays, and a query that fits runs.
    let r = db.query(&Query::new("count(1 to 10)")).await.unwrap();
    assert_eq!(r.items[0].text(), "10");
}
