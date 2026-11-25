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
        5 => s
            .store_document("dict", "a/2.xml", StoreMode::Create, doc())
            .map(drop),
        6 => s
            .store_document("dict", "b/2.xml", StoreMode::Create, doc())
            .map(drop),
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
            write_folders: Vec::new(),
            folder_roots: Vec::new(),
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

/// A user with `manage-users` may only hand out what they hold (decision
/// 72): `manage-users` must not lead to more privileges than the manager
/// has (security baseline finding H2).
#[test]
fn managers_hand_out_only_what_they_hold() {
    let mut grants = server(ServerPrivilege::ManageUsers);
    grants.extend(on_a(Privilege::Write));
    let (_dir, engine) = setup(&grants);
    let (a, u) = (engine.session("admin"), engine.session("u"));
    let denied = |r: Result<(), EngineError>| r.unwrap_err().code.to_string();
    a.create_user("v", PASSWORD).unwrap();
    u.create_role("mine").unwrap();

    // Not the admin role, to anyone, themselves included.
    assert_eq!(denied(u.add_role("u", "admin")), "urdr:PERM0001");
    assert_eq!(denied(u.add_role("v", "admin")), "urdr:PERM0001");

    // Not privileges they lack, to a role or to a user.
    for g in [
        Grant::Server {
            privilege: ServerPrivilege::Files,
        },
        Grant::Server {
            privilege: ServerPrivilege::Processes,
        },
        Grant::Server {
            privilege: ServerPrivilege::CreateDatabase,
        },
        Grant::Database {
            database: "dict".into(),
            privilege: Privilege::Read,
        },
        Grant::Collection {
            database: "dict".into(),
            collection: "a".into(),
            privilege: Privilege::Manage,
        },
        Grant::Collection {
            database: "dict".into(),
            collection: "b".into(),
            privilege: Privilege::Read,
        },
    ] {
        assert_eq!(denied(u.grant("mine", g.clone())), "urdr:PERM0001", "{g}");
        assert_eq!(denied(u.grant("r", g.clone())), "urdr:PERM0001", "{g}");
        assert_eq!(denied(u.grant_user("u", g.clone())), "urdr:PERM0001", "{g}");
    }
    // Still refused: u gained nothing.
    assert_eq!(
        denied(u.create_collection("dict", "b/new")),
        "urdr:PERM0001"
    );

    // What they hold, or less of it, they may hand out.
    for g in [
        Grant::Server {
            privilege: ServerPrivilege::ManageUsers,
        },
        Grant::Collection {
            database: "dict".into(),
            collection: "a".into(),
            privilege: Privilege::Read,
        },
        Grant::Collection {
            database: "dict".into(),
            collection: "a/sub".into(),
            privilege: Privilege::Write,
        },
    ] {
        u.grant("mine", g.clone()).unwrap();
        u.grant_user("v", g).unwrap();
    }
    u.add_role("v", "mine").unwrap();
    u.add_role("v", "r").unwrap();

    // A role with a grant the manager lacks cannot be given out.
    a.create_role("files").unwrap();
    a.grant(
        "files",
        Grant::Server {
            privilege: ServerPrivilege::Files,
        },
    )
    .unwrap();
    assert_eq!(denied(u.add_role("u", "files")), "urdr:PERM0001");
    assert_eq!(denied(u.add_role("v", "files")), "urdr:PERM0001");

    // An administrator can still give anything.
    a.add_role("v", "files").unwrap();
    a.grant(
        "mine",
        Grant::Server {
            privilege: ServerPrivilege::Network,
        },
    )
    .unwrap();
}

/// Taking over a more privileged account would also be a way up: a
/// manager may only change the password of, or drop, users whose every
/// privilege they hold (decision 76).
#[test]
fn managers_cannot_take_over_stronger_accounts() {
    let (_dir, engine) = setup(&server(ServerPrivilege::ManageUsers));
    let (a, u) = (engine.session("admin"), engine.session("u"));
    let denied = |r: Result<(), EngineError>| r.unwrap_err().code.to_string();
    for name in ["boss", "reader", "peer"] {
        a.create_user(name, PASSWORD).unwrap();
    }
    a.add_role("boss", "admin").unwrap();
    a.grant_user("reader", on_db(Privilege::Read).remove(0))
        .unwrap();
    a.add_role("peer", "r").unwrap();

    for name in ["boss", "reader"] {
        assert_eq!(
            denied(u.set_password(name, "another long password")),
            "urdr:PERM0001",
            "{name}"
        );
        assert_eq!(denied(u.drop_user(name)), "urdr:PERM0001", "{name}");
    }
    // An equal, or weaker, account is fine.
    u.set_password("peer", "another long password").unwrap();
    u.drop_user("peer").unwrap();
    // Administrators may manage anyone but the built-in administrator.
    a.set_password("boss", "another long password").unwrap();
    a.drop_user("reader").unwrap();
}
