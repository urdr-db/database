//! Backups through the engine (decision `database-backup`): a backup
//! restores to exactly what was committed when it began, under a new name
//! only, survives a restart and a drop of its database, and follows the
//! permission rules of spec/protocol §4c.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use urdr_engine::{
    AccessControl, BackupState, CancelToken, DocumentRef, Engine, Grant, OutputMethod, Privilege,
    QueryRequest, ScramCredential, ServerPrivilege, Session, StoreMode,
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

/// A backup does not wait for an open transaction, nor holds what it has
/// not committed.
#[test]
fn a_backup_beside_an_open_transaction_leaves_its_changes_out() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let docs = documents(&a, "dict");
    let t = a.begin("dict").unwrap();
    // New names and paths, which are not versioned.
    t.store_document(
        "c/open.xml",
        StoreMode::Create,
        b"<never><seen/></never>".to_vec(),
    )
    .unwrap();
    t.delete_document("c/1.xml").unwrap();
    let info = a.backup_database("dict").unwrap();
    t.commit().unwrap();
    assert_ne!(documents(&a, "dict"), docs);
    a.restore_database("dict", &info.id, "copy").unwrap();
    assert_eq!(documents(&a, "copy"), docs);
    // The restored database takes the same names and paths itself.
    a.store_document(
        "copy",
        "c/open.xml",
        StoreMode::Create,
        b"<never><seen/></never>".to_vec(),
    )
    .unwrap();
    assert_eq!(documents(&a, "copy").len(), docs.len() + 1);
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

/// Copies backup `id` of `db` from `from` into a new upload on `to`, in
/// pieces of `piece` bytes, last piece first, and finishes it.
fn copy_backup(
    from: &Session,
    to: &Session,
    db: &str,
    id: &str,
    piece: usize,
) -> urdr_engine::BackupInfo {
    let files = from.backup_files(db, id).unwrap();
    let upload = to.start_backup_upload(db).unwrap();
    for file in &files {
        let mut pieces = Vec::new();
        let mut offset = 0u64;
        loop {
            let data = from
                .read_backup_file(db, id, &file.path, offset, piece)
                .unwrap();
            if data.is_empty() && offset > 0 {
                break;
            }
            let len = data.len() as u64;
            pieces.push((offset, data));
            offset += len;
            if len == 0 {
                break;
            }
        }
        assert_eq!(offset, file.size, "{}", file.path);
        for (offset, data) in pieces.into_iter().rev() {
            to.write_backup_upload(db, &upload, &file.path, offset, &data)
                .unwrap();
        }
    }
    to.finish_backup_upload(db, &upload, &files).unwrap()
}

#[test]
fn a_copied_backup_restores_on_another_server() {
    let dir = tempfile::tempdir().unwrap();
    let there = tempfile::tempdir().unwrap();
    let (e, f) = (engine(dir.path()), engine(there.path()));
    let (a, b) = (e.session("admin"), f.session("admin"));
    fill(&a);
    let info = a.backup_database("dict").unwrap();

    let files = a.backup_files("dict", &info.id).unwrap();
    assert!(files.iter().any(|f| f.path == "backup.json"));
    assert!(
        files
            .iter()
            .all(|f| f.path == "backup.json" || f.path.starts_with("database/"))
    );
    assert_eq!(files.iter().map(|f| f.size).sum::<u64>(), info.bytes);

    let copied = copy_backup(&a, &b, "dict", &info.id, 4096);
    assert_eq!(copied.id, info.id, "the id comes from when it was taken");
    assert_eq!(
        (copied.created_unix_millis, copied.records),
        (info.created_unix_millis, info.records)
    );
    assert_eq!(b.list_backups(None).unwrap(), vec![copied.clone()]);
    b.restore_database("dict", &copied.id, "dict").unwrap();
    assert_eq!(documents(&b, "dict"), documents(&a, "dict"));
    assert_eq!(count_entries(&b, "dict"), count_entries(&a, "dict"));

    // Back to the server it came from, beside the original.
    let again = copy_backup(&b, &a, "dict", &copied.id, 1 << 20);
    assert_eq!(again.id, format!("{}-2", info.id));
    assert_eq!(a.list_backups(Some("dict")).unwrap().len(), 2);

    // Reads past the end give nothing.
    let manifest = files.iter().find(|f| f.path == "backup.json").unwrap();
    let past = a.read_backup_file("dict", &info.id, "backup.json", manifest.size + 9, 10);
    assert!(past.unwrap().is_empty());
}

#[test]
fn an_upload_must_be_a_whole_backup() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let info = a.backup_database("dict").unwrap();
    let files = a.backup_files("dict", &info.id).unwrap();
    let code = |r: Result<urdr_engine::BackupInfo, urdr_engine::EngineError>| {
        r.unwrap_err().code.to_string()
    };

    // A file short of its listed size.
    let upload = a.start_backup_upload("dict").unwrap();
    for f in &files {
        let data = a
            .read_backup_file("dict", &info.id, &f.path, 0, usize::MAX)
            .unwrap();
        let keep = if f.path == "backup.json" {
            data.len()
        } else {
            data.len() / 2
        };
        a.write_backup_upload("dict", &upload, &f.path, 0, &data[..keep])
            .unwrap();
    }
    assert_eq!(
        code(a.finish_backup_upload("dict", &upload, &files)),
        "urdr:RES0003"
    );
    a.cancel_backup_upload("dict", &upload).unwrap();
    let err = a.finish_backup_upload("dict", &upload, &files).unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0001", "{err:?}");

    // Files that hold no backup.
    let upload = a.start_backup_upload("new").unwrap();
    a.write_backup_upload("new", &upload, "database/x", 0, b"x")
        .unwrap();
    let listed = [urdr_engine::BackupFile {
        path: "database/x".into(),
        size: 1,
    }];
    assert_eq!(
        code(a.finish_backup_upload("new", &upload, &listed)),
        "urdr:RES0003"
    );
    a.write_backup_upload("new", &upload, "backup.json", 0, b"{}")
        .unwrap();
    let listed = [
        urdr_engine::BackupFile {
            path: "backup.json".into(),
            size: 2,
        },
        listed[0].clone(),
    ];
    assert_eq!(
        code(a.finish_backup_upload("new", &upload, &listed)),
        "urdr:RES0003"
    );

    // Paths that leave the upload, and tokens that are none.
    for path in ["../backup.json", "database/../../x", "/tmp/x", "other"] {
        let err = a
            .write_backup_upload("new", &upload, path, 0, b"x")
            .unwrap_err();
        assert_eq!(err.code.to_string(), "urdr:RES0003", "{path}: {err:?}");
        let err = a
            .read_backup_file("dict", &info.id, path, 0, 10)
            .unwrap_err();
        assert_eq!(err.code.to_string(), "urdr:RES0003", "{path}: {err:?}");
    }
    let err = a
        .write_backup_upload("new", "../../dict", "backup.json", 0, b"x")
        .unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0003", "{err:?}");
    assert!(dir.path().join("databases").read_dir().unwrap().count() > 0);

    // An unfinished upload is gone after a restart, and was never listed.
    assert_eq!(a.list_backups(None).unwrap(), vec![info]);
    drop((a, e));
    let e = engine(dir.path());
    let a = e.session("admin");
    let err = a
        .write_backup_upload("new", &upload, "backup.json", 0, b"{}")
        .unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0001", "{err:?}");
}

#[test]
fn only_administrators_copy_backups() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let info = a.backup_database("dict").unwrap();
    a.create_user("m", "a long password").unwrap();
    a.grant_user(
        "m",
        Grant::Database {
            database: "dict".into(),
            privilege: Privilege::Manage,
        },
    )
    .unwrap();
    let m = e.session("m");
    // A manager may make and list the backup, but not take its data away
    // nor bring one in.
    assert_eq!(m.list_backups(None).unwrap(), vec![info.clone()]);
    let upload = a.start_backup_upload("dict").unwrap();
    let errors = [
        m.backup_files("dict", &info.id).map(drop).unwrap_err(),
        m.read_backup_file("dict", &info.id, "backup.json", 0, 10)
            .map(drop)
            .unwrap_err(),
        m.start_backup_upload("dict").map(drop).unwrap_err(),
        m.write_backup_upload("dict", &upload, "backup.json", 0, b"{}")
            .unwrap_err(),
        m.finish_backup_upload("dict", &upload, &[])
            .map(drop)
            .unwrap_err(),
        m.cancel_backup_upload("dict", &upload).unwrap_err(),
    ];
    for err in errors {
        assert_eq!(err.code.to_string(), "urdr:PERM0001", "{err:?}");
    }
}

/// What [`Engine::verify_backups`] says about each backup in `dir`.
fn verified(dir: &Path, database: Option<&str>) -> Vec<(String, BackupState)> {
    let mut out = Vec::new();
    Engine::verify_backups(&dir.join("backups"), database, |c| {
        out.push((format!("{}/{}", c.database, c.id), c.state));
    })
    .unwrap();
    out
}

/// Changes one bit in the middle of `file`.
fn flip_a_bit(file: &Path) {
    let mut bytes = std::fs::read(file).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(file, bytes).unwrap();
}

/// A backup that changed since it was made is found out before anyone
/// relies on it, and is never restored.
#[test]
fn a_damaged_backup_is_found_and_not_restored() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let id = a.backup_database("dict").unwrap().id;
    let name = format!("dict/{id}");
    let copy = dir.path().join("backups/dict").join(&id);
    let data = copy.join("database/data.urdr");
    assert_eq!(
        verified(dir.path(), None),
        [(name.clone(), BackupState::Whole)]
    );

    let refused = |what: &str| {
        let [(_, BackupState::Damaged(why))] = &verified(dir.path(), Some("dict"))[..] else {
            panic!("{what}: not found out");
        };
        assert!(why.contains(what), "{why}");
        let err = a.restore_database("dict", &id, "again").unwrap_err();
        assert_eq!(err.code.to_string(), "urdr:STOR0001");
        assert!(err.message.contains(what), "{}", err.message);
        assert_eq!(a.databases().unwrap(), ["dict"]);
        assert_eq!(dir.path().join("databases").read_dir().unwrap().count(), 2);
    };
    flip_a_bit(&data);
    refused("data.urdr is not as it was written");
    flip_a_bit(&data);
    std::fs::write(copy.join("database/extra"), b"").unwrap();
    refused("the file extra");
    std::fs::remove_file(copy.join("database/extra")).unwrap();
    std::fs::rename(&data, copy.join("away")).unwrap();
    refused("data.urdr is missing");
    std::fs::rename(copy.join("away"), &data).unwrap();

    // Whole again: it restores. Another database's backups are left out
    // when one is asked for.
    a.restore_database("dict", &id, "again").unwrap();
    assert_eq!(documents(&a, "again"), documents(&a, "dict"));
    a.backup_database("again").unwrap();
    assert_eq!(verified(dir.path(), None).len(), 2);
    assert_eq!(
        verified(dir.path(), Some("dict")),
        [(name, BackupState::Whole)]
    );
}

/// Backups made before there were checksums still restore.
#[test]
fn a_backup_without_checksums_is_restored_unchecked() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let id = a.backup_database("dict").unwrap().id;
    let copy = dir.path().join("backups/dict").join(&id);
    std::fs::write(
        copy.join("backup.json"),
        br#"{"created_unix_millis":1,"records":1}"#,
    )
    .unwrap();
    assert_eq!(
        verified(dir.path(), None),
        [(format!("dict/{id}"), BackupState::NoChecksums)]
    );
    a.restore_database("dict", &id, "again").unwrap();
    assert_eq!(documents(&a, "again"), documents(&a, "dict"));

    // A manifest that cannot be read is damage, not a missing checksum.
    std::fs::write(copy.join("backup.json"), b"{\"created").unwrap();
    assert!(matches!(
        verified(dir.path(), None)[..],
        [(_, BackupState::Damaged(_))]
    ));
}

/// An upload that arrives in full, but changed on the way, is refused.
#[test]
fn an_upload_that_changed_on_the_way_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let a = e.session("admin");
    fill(&a);
    let id = a.backup_database("dict").unwrap().id;
    let files = a.backup_files("dict", &id).unwrap();
    let upload = a.start_backup_upload("dict").unwrap();
    let send = |path: &str, change: bool| {
        let mut data = a
            .read_backup_file("dict", &id, path, 0, usize::MAX)
            .unwrap();
        let middle = data.len() / 2;
        data[middle] ^= u8::from(change);
        a.write_backup_upload("dict", &upload, path, 0, &data)
            .unwrap();
    };
    for f in &files {
        send(&f.path, f.path == "database/data.urdr");
    }
    let err = a.finish_backup_upload("dict", &upload, &files).unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:RES0003");
    assert!(err.message.contains("data.urdr"), "{}", err.message);
    // Sent again as it is, it is taken.
    send("database/data.urdr", false);
    a.finish_backup_upload("dict", &upload, &files).unwrap();
    assert_eq!(verified(dir.path(), None).len(), 2);
}
