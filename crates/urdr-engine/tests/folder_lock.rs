//! One engine at a time may have a folder of databases open: a second one
//! would change the files under the first.

use urdr_engine::{DEFAULT_CACHE_BYTES, Engine, ErrorCode, StoreMode};

fn admin_only() -> std::sync::Arc<urdr_engine::AccessControl> {
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin))
}

fn assert_in_use<T: std::fmt::Debug>(result: Result<T, urdr_engine::EngineError>) {
    let e = result.unwrap_err();
    assert_eq!(e.code, ErrorCode::STOR0001);
    assert!(e.message.contains("already in use"), "{}", e.message);
}

#[test]
fn a_second_engine_is_refused_until_the_first_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), admin_only()).unwrap();
    let session = engine.clone().session("admin");
    session.create_database("d").unwrap();
    session.create_collection("d", "c").unwrap();
    let store = |name: &str| {
        session.store_document(
            "d",
            &format!("c/{name}.xml"),
            StoreMode::Create,
            b"<a/>".to_vec(),
        )
    };
    store("before").unwrap();

    assert_in_use(Engine::open(dir.path(), admin_only()));
    store("after").unwrap();

    // A clone still works in the folder, so it stays locked.
    drop(engine);
    assert_in_use(Engine::open(dir.path(), admin_only()));

    drop(session);
    let again = Engine::open(dir.path(), admin_only())
        .unwrap()
        .session("admin");
    for name in ["before", "after"] {
        again
            .retrieve_document("d", &format!("c/{name}.xml"))
            .unwrap();
    }
}

#[test]
fn an_upgrade_is_refused_beside_an_open_engine() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::open(dir.path(), admin_only()).unwrap();
    engine.session("admin").create_database("d").unwrap();
    for check in [true, false] {
        assert_in_use(Engine::upgrade(
            dir.path(),
            None,
            DEFAULT_CACHE_BYTES,
            check,
        ));
    }
    drop(engine);
    let reports = Engine::upgrade(dir.path(), None, DEFAULT_CACHE_BYTES, true).unwrap();
    assert_eq!(reports.len(), 1);
    // The upgrade gave the folder back.
    Engine::open(dir.path(), admin_only()).unwrap();
}

/// Upgrading a folder that does not exist does nothing and does not make
/// it.
#[test]
fn an_upgrade_of_a_missing_folder_makes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("databases");
    let reports = Engine::upgrade(&root, None, DEFAULT_CACHE_BYTES, false).unwrap();
    assert!(reports.is_empty());
    assert!(!root.exists());
}
