//! Permission matrix (P1-21): every operation as every kind of role.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, Privilege, QueryRequest,
    Sandbox, SandboxConfig, ScramCredential, ServerPrivilege, Session, StoreMode,
};

const PASSWORD: &str = "a long enough password";

/// The order to run `OPS` in on one engine: reads first, removals last,
/// so an allowed operation never changes the outcome of a later one.
const ORDER: [usize; 17] = [7, 8, 10, 11, 12, 14, 15, 16, 0, 2, 3, 5, 6, 13, 9, 4, 1];

/// The operations, in the order of the columns below.
const OPS: [&str; 17] = [
    "create database",
    "drop database",
    "create collection a/new",
    "create collection b/new",
    "drop collection a/sub",
    "store a/2.xml",
    "store b/2.xml",
    "retrieve a/1.xml",
    "retrieve b/1.xml",
    "delete a/1.xml",
    "query a/1.xml",
    "query b/1.xml",
    "retrieve other/c/1.xml",
    "create user",
    "use a file in an open folder",
    "connect to an open host",
    "run an open program",
];

/// Runs operation `op` of `OPS` as `s`, on an engine set up in `root`.
fn run(s: &Session, op: usize, root: &Path) -> Result<(), EngineError> {
    let query = |path: &str| {
        let request = QueryRequest {
            query: "/*".into(),
            context: Some(DocumentRef {
                database: "dict".into(),
                path: path.into(),
            }),
            ..QueryRequest::default()
        };
        s.execute(&request, &CancelToken::new()).map(drop)
    };
    let doc = || b"<x/>".to_vec();
    match op {
        0 => s.create_database("new"),
        1 => s.drop_database("dict"),
        2 => s.create_collection("dict", "a/new"),
        3 => s.create_collection("dict", "b/new"),
        4 => s.drop_collection("dict", "a/sub"),
        5 => s.store_document("dict", "a/2.xml", StoreMode::Create, doc()),
        6 => s.store_document("dict", "b/2.xml", StoreMode::Create, doc()),
        7 => s.retrieve_document("dict", "a/1.xml").map(drop),
        8 => s.retrieve_document("dict", "b/1.xml").map(drop),
        9 => s.delete_document("dict", "a/1.xml"),
        10 => query("a/1.xml"),
        11 => query("b/1.xml"),
        12 => s.retrieve_document("other", "c/1.xml").map(drop),
        13 => s.create_user("someone", PASSWORD),
        14 => s.sandbox_file(&root.join("open/f.xml")).map(drop),
        15 => s.sandbox_host("example.org", 443),
        16 => s
            .sandbox_program(&std::env::current_exe().unwrap())
            .map(drop),
        _ => unreachable!(),
    }
}

/// A fresh engine with databases `dict` (collections `a`, `a/sub`, `b`)
/// and `other` (collection `c`), each collection holding `1.xml`, and a
/// user `u` whose one role has `grants`. Its sandbox opens the folder
/// `open`, the host `example.org` and this test program.
fn setup(grants: &[Grant]) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let (data, open) = (dir.path().join("data"), dir.path().join("open"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&open).unwrap();
    let sandbox = Sandbox::new(
        &SandboxConfig {
            folders: vec![open.clone()],
            hosts: vec!["example.org".into()],
            programs: vec![std::env::current_exe().unwrap()],
        },
        &[&data],
    )
    .unwrap();
    let engine = Engine::open(&data, Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .with_sandbox(sandbox);
    let a = engine.session("admin");
    for (db, colls) in [("dict", &["a", "a/sub", "b"][..]), ("other", &["c"][..])] {
        a.create_database(db).unwrap();
        for c in colls {
            a.create_collection(db, c).unwrap();
            a.store_document(
                db,
                &format!("{c}/1.xml"),
                StoreMode::Create,
                b"<x/>".to_vec(),
            )
            .unwrap();
        }
    }
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    for g in grants {
        a.grant("r", g.clone()).unwrap();
    }
    (dir, engine)
}

fn on_db(privilege: Privilege) -> Vec<Grant> {
    vec![Grant::Database {
        database: "dict".into(),
        privilege,
    }]
}

fn on_a(privilege: Privilege) -> Vec<Grant> {
    vec![Grant::Collection {
        database: "dict".into(),
        collection: "a".into(),
        privilege,
    }]
}

fn server(privilege: ServerPrivilege) -> Vec<Grant> {
    vec![Grant::Server { privilege }]
}

#[test]
fn every_operation_as_every_role() {
    // One row per role; `y` where the operation is allowed, `-` where it
    // must fail with urdr:PERM0001. Columns follow `OPS`.
    let rows: Vec<(&str, Vec<Grant>, &str)> = vec![
        ("no grants", vec![], "-----------------"),
        ("read on dict", on_db(Privilege::Read), "-------yy-yy-----"),
        (
            "write on dict",
            on_db(Privilege::Write),
            "-----yyyyyyy-----",
        ),
        (
            "manage on dict",
            on_db(Privilege::Manage),
            "-yyyyyyyyyyy-----",
        ),
        ("read on dict/a", on_a(Privilege::Read), "-------y--y------"),
        (
            "write on dict/a",
            on_a(Privilege::Write),
            "-----y-y-yy------",
        ),
        (
            "manage on dict/a",
            on_a(Privilege::Manage),
            "--y-yy-y-yy------",
        ),
        (
            "create-database",
            server(ServerPrivilege::CreateDatabase),
            "y----------------",
        ),
        (
            "manage-users",
            server(ServerPrivilege::ManageUsers),
            "-------------y---",
        ),
        ("files", server(ServerPrivilege::Files), "--------------y--"),
        (
            "network",
            server(ServerPrivilege::Network),
            "---------------y-",
        ),
        (
            "processes",
            server(ServerPrivilege::Processes),
            "----------------y",
        ),
    ];
    let mut wrong = Vec::new();
    for (role, grants, expected) in &rows {
        let expected: Vec<char> = expected.chars().collect();
        let (dir, engine) = setup(grants);
        for op in ORDER {
            let want = expected[op];
            let got = run(&engine.session("u"), op, dir.path());
            match (want, got) {
                ('y', Ok(())) => {}
                ('-', Err(e)) if e.code.to_string() == "urdr:PERM0001" => {}
                (_, got) => wrong.push(format!("{role}: {}: {got:?}", OPS[op])),
            }
        }
    }
    // The administrator may do everything.
    let (dir, engine) = setup(&[]);
    for op in ORDER {
        if let Err(e) = run(&engine.session("admin"), op, dir.path()) {
            wrong.push(format!("admin: {}: {e:?}", OPS[op]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_refusal_does_not_reveal_what_exists() {
    let (_dir, engine) = setup(&on_a(Privilege::Read));
    let u = engine.session("u");
    let code = |r: Result<std::sync::Arc<[u8]>, EngineError>| r.unwrap_err().code.to_string();
    // Outside the grant, missing and present look the same.
    assert_eq!(
        code(u.retrieve_document("dict", "b/1.xml")),
        "urdr:PERM0001"
    );
    assert_eq!(
        code(u.retrieve_document("dict", "b/9.xml")),
        "urdr:PERM0001"
    );
    assert_eq!(
        code(u.retrieve_document("nope", "b/9.xml")),
        "urdr:PERM0001"
    );
    // Inside it, a missing document is reported as missing.
    assert_eq!(code(u.retrieve_document("dict", "a/9.xml")), "urdr:RES0001");
}

#[test]
fn changes_take_effect_at_once() {
    let (_dir, engine) = setup(&[]);
    let (a, u) = (engine.session("admin"), engine.session("u"));
    assert!(u.retrieve_document("dict", "a/1.xml").is_err());
    a.grant("r", on_db(Privilege::Read).remove(0)).unwrap();
    u.retrieve_document("dict", "a/1.xml").unwrap();
    a.remove_role("u", "r").unwrap();
    assert!(u.retrieve_document("dict", "a/1.xml").is_err());
    a.add_role("u", "r").unwrap();
    a.drop_user("u").unwrap();
    assert!(u.retrieve_document("dict", "a/1.xml").is_err());
}

#[test]
fn dropped_data_takes_its_grants_along() {
    let (_dir, engine) = setup(&on_a(Privilege::Manage));
    let a = engine.session("admin");
    a.drop_collection("dict", "a").unwrap();
    a.create_collection("dict", "a").unwrap();
    // A new collection of the same name does not inherit the old grant.
    assert!(a.roles().unwrap().iter().all(|(_, g)| g.is_empty()));
    assert!(
        engine
            .session("u")
            .create_collection("dict", "a/x")
            .is_err()
    );
}

#[test]
fn users_manage_their_own_password_only() {
    let (_dir, engine) = setup(&[]);
    let a = engine.session("admin");
    a.create_user("v", PASSWORD).unwrap();
    let u = engine.session("u");
    u.set_password("u", "another long password").unwrap();
    assert_eq!(
        u.set_password("v", "another long password")
            .unwrap_err()
            .code
            .to_string(),
        "urdr:PERM0001"
    );
    assert_eq!(
        u.set_password("u", "short").unwrap_err().code.to_string(),
        "urdr:RES0003"
    );
    assert!(u.users().is_err());
    assert!(a.drop_user("admin").is_err());
    assert!(a.drop_role("admin").is_err());
}

#[test]
fn creators_manage_what_they_create() {
    let (_dir, engine) = setup(&server(ServerPrivilege::CreateDatabase));
    let (a, u) = (engine.session("admin"), engine.session("u"));
    a.create_user("v", PASSWORD).unwrap();
    a.add_role("v", "r").unwrap();
    let v = engine.session("v");

    u.create_database("mine").unwrap();
    u.create_collection("mine", "c").unwrap();
    u.store_document("mine", "c/1.xml", StoreMode::Create, b"<x/>".to_vec())
        .unwrap();
    // The grant is u's own, not the role's: v, with the same role, has
    // no access.
    let denied = |r: Result<(), EngineError>| r.unwrap_err().code.to_string();
    assert_eq!(denied(v.create_collection("mine", "d")), "urdr:PERM0001");
    let own = Grant::Database {
        database: "mine".into(),
        privilege: Privilege::Manage,
    };
    let users = a.users().unwrap();
    assert_eq!(
        users.iter().find(|i| i.name == "u").unwrap().grants,
        std::slice::from_ref(&own)
    );

    // Dropping the database takes the grant along: v creating one of the
    // same name later does not let u in.
    u.drop_database("mine").unwrap();
    v.create_database("mine").unwrap();
    assert_eq!(denied(u.create_collection("mine", "c")), "urdr:PERM0001");
    v.create_collection("mine", "c").unwrap();

    // An administrator can take the grant away.
    a.revoke_user("v", &own).unwrap();
    assert_eq!(denied(v.create_collection("mine", "d")), "urdr:PERM0001");
}
