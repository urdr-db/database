//! Backups through the engine (decision `database-backup`): a backup
//! restores to exactly what was committed when it began, under a new name
//! only, survives a restart and a drop of its database, and follows the
//! permission rules of spec/protocol §4c.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, Grant, OutputMethod, Privilege, QueryRequest,
    ScramCredential, ServerPrivilege, Session, StoreMode,
};

const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

fn engine(dir: &Path) -> Engine {
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let access = AccessControl::in_memory(admin);
    Engine::open(dir.join("databases"), Arc::new(access))
        .unwrap()
        .with_backups(dir.join("backups"))
        .unwrap()
}

/// Every document of collection `c` of `db`, by name, with its bytes.
fn documents(s: &Session, db: &str) -> Vec<(String, Vec<u8>)> {
    s.list(db, "c")
        .unwrap()
        .into_iter()
        .map(|r| {
            let data = s.retrieve_document(db, &format!("c/{}", r.name)).unwrap();
            (r.name, data.to_vec())
        })
        .collect()
}

fn count_entries(s: &Session, db: &str) -> String {
    let request = QueryRequest {
        query: "count(//entry)".into(),
        output_method: Some(OutputMethod::Xml),
        context: Some(DocumentRef {
            database: db.into(),
            path: "haller/1.xml".into(),
        }),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())
        .unwrap()
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect()
}

fn fill(s: &Session) {
    s.create_database("dict").unwrap();
    s.create_collection("dict", "haller").unwrap();
    s.create_collection("dict", "c").unwrap();
    let haller = std::fs::read(HALLER).unwrap();
    s.store_document("dict", "haller/1.xml", StoreMode::Create, haller)
        .unwrap();
    for n in 0..60u32 {
        let body = format!("<d n='{n}'>{}</d>", "word ".repeat(20));
        s.store_document(
            "dict",
            &format!("c/{n}.xml"),
            StoreMode::Create,
            body.into(),
        )
        .unwrap();
    }
}

#[test]
fn a_restore_gives_back_the_data_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let docs = documents(&a, "dict");
    let entries = count_entries(&a, "dict");

    let info = a.backup_database("dict").unwrap();
    assert_eq!(info.database, "dict");
    assert!(info.records > 0 && info.bytes > 0, "{info:?}");
    assert_eq!(a.list_backups(None).unwrap(), vec![info.clone()]);

    // The database goes on; the backup does not follow.
    a.delete_document("dict", "c/1.xml").unwrap();
    a.store_document("dict", "c/new.xml", StoreMode::Create, b"<new/>".to_vec())
        .unwrap();
    let now = documents(&a, "dict");

    a.restore_database("dict", &info.id, "dict2").unwrap();
    assert_eq!(documents(&a, "dict2"), docs);
    assert_eq!(count_entries(&a, "dict2"), entries);
    assert_eq!(documents(&a, "dict"), now);
    // The restored database is a database like any other.
    a.store_document("dict2", "c/more.xml", StoreMode::Create, b"<m/>".to_vec())
        .unwrap();

    // Restore never replaces a database.
    let err = a.restore_database("dict", &info.id, "dict").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0002", "{err:?}");
    assert_eq!(documents(&a, "dict"), now);

    // Everything survives a restart; a second backup sorts after the first.
    drop((a, e));
    let e = engine(dir.path());
    let a = e.session("admin");
    let second = a.backup_database("dict").unwrap();
    assert!(second.id > info.id, "{} then {}", info.id, second.id);
    let listed = a.list_backups(Some("dict")).unwrap();
    assert_eq!(
        listed.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
        [info.id.as_str(), second.id.as_str()]
    );
    assert!(a.list_backups(Some("dict2")).unwrap().is_empty());

    // Backups outlive their database.
    a.drop_database("dict").unwrap();
    a.restore_database("dict", &info.id, "dict").unwrap();
    assert_eq!(documents(&a, "dict"), docs);

    a.delete_backup("dict", &info.id).unwrap();
    assert_eq!(a.list_backups(None).unwrap(), vec![second]);
    let err = a.restore_database("dict", &info.id, "dict3").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0001", "{err:?}");
    let err = a.delete_backup("dict", "../../databases").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0003", "{err:?}");
}

/// A backup taken while another thread stores documents one after the
/// other holds exactly the documents stored before it began: a prefix.
#[test]
fn a_backup_during_writes_holds_a_moment() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("dict").unwrap();
    a.create_collection("dict", "c").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let s = e.session("admin");
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut n = 0u32;
            while !stop.load(Ordering::Relaxed) || n < 50 {
                let body = format!("<d n='{n}'/>");
                s.store_document(
                    "dict",
                    &format!("c/{n:05}.xml"),
                    StoreMode::Create,
                    body.into(),
                )
                .unwrap();
                n += 1;
            }
            n
        })
    };
    while a.list("dict", "c").unwrap().len() < 20 {
        std::thread::yield_now();
    }
    let info = a.backup_database("dict").unwrap();
    stop.store(true, Ordering::Relaxed);
    let written = writer.join().unwrap();

    a.restore_database("dict", &info.id, "copy").unwrap();
    let names: Vec<String> = a
        .list("copy", "c")
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert!(
        names.len() >= 20 && names.len() as u32 <= written,
        "{}",
        names.len()
    );
    let prefix: Vec<String> = (0..names.len()).map(|n| format!("{n:05}.xml")).collect();
    assert_eq!(names, prefix);
}

#[test]
fn managers_back_up_and_administrators_restore() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("dict").unwrap();
    a.create_database("other").unwrap();
    for (user, database, privilege) in [
        ("m", "dict", Privilege::Manage),
        ("r", "dict", Privilege::Read),
        ("o", "other", Privilege::Manage),
    ] {
        a.create_user(user, "a long password").unwrap();
        a.grant_user(
            user,
            Grant::Database {
                database: database.into(),
                privilege,
            },
        )
        .unwrap();
    }
    let (m, r, o) = (e.session("m"), e.session("r"), e.session("o"));

    let info = m.backup_database("dict").unwrap();
    let other = o.backup_database("other").unwrap();
    let err = r.backup_database("dict").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:PERM0001", "{err:?}");
    let err = m.backup_database("other").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:PERM0001", "{err:?}");

    // Each sees the backups of what they manage; the administrator all.
    assert_eq!(m.list_backups(None).unwrap(), vec![info.clone()]);
    assert_eq!(o.list_backups(None).unwrap(), vec![other.clone()]);
    assert!(r.list_backups(None).unwrap().is_empty());
    assert!(m.list_backups(Some("other")).unwrap().is_empty());
    assert_eq!(a.list_backups(None).unwrap(), vec![info.clone(), other]);

    // Restoring and deleting are for administrators.
    for err in [
        m.restore_database("dict", &info.id, "dict2").unwrap_err(),
        m.delete_backup("dict", &info.id).unwrap_err(),
    ] {
        assert_eq!(err.code.to_string(), "urdr:PERM0001", "{err:?}");
    }
    a.restore_database("dict", &info.id, "dict2").unwrap();
    // Grants are not restored: the manager of dict cannot see dict2.
    assert!(m.list("dict2", "").is_err());
}

#[test]
fn backups_need_a_folder_and_crashes_leave_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let plain = Engine::open(
        dir.path().join("databases"),
        Arc::new(AccessControl::in_memory(admin)),
    )
    .unwrap();
    let a = plain.session("admin");
    a.create_database("dict").unwrap();
    let err = a.backup_database("dict").unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:NIMP0001", "{err:?}");
    drop((a, plain));

    // What an interrupted backup left is removed at the next start.
    let left = dir.path().join("backups").join("dict").join("~backup-7");
    std::fs::create_dir_all(left.join("database")).unwrap();
    let e = engine(dir.path());
    assert!(!left.exists());
    assert!(e.session("admin").list_backups(None).unwrap().is_empty());
}

#[test]
fn managing_users_does_not_reach_backups() {
    // A user who manages users but holds nothing on a database must not
    // get its data through a backup: restoring hands the data to whoever
    // restores (decision `database-backup`, decision 76).
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let info = a.backup_database("dict").unwrap();
    a.create_user("u", "a long password").unwrap();
    a.grant_user(
        "u",
        Grant::Server {
            privilege: ServerPrivilege::ManageUsers,
        },
    )
    .unwrap();
    a.create_user("root", "a long password").unwrap();
    a.add_role("root", "admin").unwrap();
    let (u, root) = (e.session("u"), e.session("root"));

    assert!(u.list_backups(None).unwrap().is_empty());
    for err in [
        u.restore_database("dict", &info.id, "mine").unwrap_err(),
        u.delete_backup("dict", &info.id).unwrap_err(),
    ] {
        assert_eq!(err.code.to_string(), "urdr:PERM0001", "{err:?}");
    }
    assert!(u.list("mine", "").is_err());

    // Holders of the admin role may, as the built-in admin may.
    assert_eq!(root.list_backups(None).unwrap(), vec![info.clone()]);
    root.restore_database("dict", &info.id, "dict2").unwrap();
    assert_eq!(count_entries(&root, "dict2"), count_entries(&a, "dict"));
    root.delete_backup("dict", &info.id).unwrap();
    assert!(a.list_backups(None).unwrap().is_empty());
}

#[test]
fn scheduled_backups_keep_the_newest_and_never_touch_manual_ones() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    a.create_database("dict").unwrap();
    a.create_database("other").unwrap();
    assert_eq!(e.database_names(), ["dict", "other"]);
    let manual = a.backup_database("dict").unwrap();
    let mut made = Vec::new();
    for _ in 0..4 {
        let done = e.scheduled_backup("dict", 2).unwrap();
        made.push(done.backup.id.clone());
        // Removed oldest first, only scheduled ones.
        assert!(!done.removed.contains(&manual.id), "{done:?}");
    }
    let ids: Vec<String> = a
        .list_backups(Some("dict"))
        .unwrap()
        .into_iter()
        .map(|b| b.id)
        .collect();
    let mut kept = vec![manual.id.clone(), made[2].clone(), made[3].clone()];
    kept.sort();
    assert_eq!(ids, kept);
    // keep 0 keeps every one.
    let done = e.scheduled_backup("dict", 0).unwrap();
    assert!(done.removed.is_empty());
    assert_eq!(a.list_backups(Some("dict")).unwrap().len(), 4);
    // A scheduled backup restores like any other.
    a.restore_database("dict", &done.backup.id, "dict-again")
        .unwrap();
    let err = e.scheduled_backup("missing", 2).unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0001", "{err:?}");
}
