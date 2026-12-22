//! A database that cannot be opened keeps only itself from being used.

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, Grant, Privilege, QueryRequest,
    ScramCredential, StoreMode,
};

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

#[test]
fn a_database_that_cannot_be_opened_leaves_the_others_usable() {
    let dir = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let access = Arc::new(AccessControl::in_memory(admin));
    let open = || {
        Engine::open(dir.path(), Arc::clone(&access))
            .unwrap()
            .with_backups(backups.path())
            .unwrap()
    };
    let engine = open();
    assert!(engine.unavailable_databases().is_empty());
    let a = engine.session("admin");
    for name in ["broken", "whole"] {
        a.create_database(name).unwrap();
        a.create_collection(name, "c").unwrap();
        a.store_document(name, "c/a.xml", StoreMode::Create, b"<a/>".to_vec())
            .unwrap();
    }
    let backup = a.backup_database("broken").unwrap();
    a.create_user("reader", "reader password").unwrap();
    for database in ["broken", "whole"] {
        let grant = Grant::Database {
            database: database.into(),
            privilege: Privilege::Read,
        };
        a.grant_user("reader", grant).unwrap();
    }
    drop((a, engine));
    std::fs::write(dir.path().join("broken/data.urdr"), b"not a database").unwrap();

    let engine = open();
    let reported = engine.unavailable_databases();
    assert_eq!(reported.len(), 1);
    assert_eq!(reported[0].0, "broken");
    let reason = &reported[0].1.message;
    assert!(reason.contains("broken"), "{reason}");

    let a = engine.session("admin");
    let query = |q: &str| -> Result<usize, EngineError> {
        let request = QueryRequest {
            query: q.into(),
            ..QueryRequest::default()
        };
        a.execute(&request, &CancelToken::new())?
            .try_fold(0, |n, item| item.map(|_| n + 1))
    };
    assert_eq!(query("doc('whole/c/a.xml')/a").unwrap(), 1);
    a.store_document("whole", "c/b.xml", StoreMode::Create, b"<b/>".to_vec())
        .unwrap();

    // Requests to the broken one say so, without the server's paths.
    let e = a.retrieve_document("broken", "c/a.xml").unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:STOR0001");
    assert!(e.message.contains("broken is unavailable"), "{}", e.message);
    let root = dir.path().display().to_string();
    assert!(!e.message.contains(&root), "{}", e.message);
    assert!(query("doc('broken/c/a.xml')").is_err());
    assert_eq!(code(a.backup_database("broken")), "urdr:STOR0001");

    // Administrators see it in the list; a reader is not told about it.
    assert_eq!(a.databases().unwrap(), ["broken", "whole"]);
    let r = engine.session("reader");
    assert_eq!(r.databases().unwrap(), ["whole"]);

    // Its name is taken until it is dropped; then its backup comes back.
    let restore = || a.restore_database("broken", &backup.id, "broken");
    assert_eq!(code(a.create_database("broken")), "urdr:RES0002");
    assert!(restore().is_err());
    a.drop_database("broken").unwrap();
    assert!(!dir.path().join("broken").exists());
    restore().unwrap();
    assert_eq!(query("doc('broken/c/a.xml')/a").unwrap(), 1);
    assert!(engine.unavailable_databases().is_empty());
}
