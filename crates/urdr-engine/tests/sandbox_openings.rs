//! Administrators open folders and hosts to queries while the server runs
//! (P1-21): hosts freely, folders only under the configuration's folder
//! roots. The server keeps them across restarts, leaves out those that no
//! longer work, and shows each user what their grants cover.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, Grant, OpenFolder, QueryRequest, Sandbox,
    SandboxConfig, ScramCredential, ServerPrivilege, Session,
};

const PASSWORD: &str = "a long enough password";

struct Setup {
    root: PathBuf,
    _dir: tempfile::TempDir,
    access: Arc<AccessControl>,
}

impl Setup {
    /// A data folder, a folder root `editions` with `letters` and `export`
    /// in it, a fixed folder `shared` and the fixed host `www.tei-c.org`.
    /// User `files` has the `files` grant, `net` the `network` grant and
    /// `plain` none.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for d in [
            "data",
            "editions/letters",
            "editions/export",
            "shared",
            "outside",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("editions/letters/a.txt"), "letter").unwrap();
        let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
        let access = Arc::new(AccessControl::in_memory(admin));
        let setup = Self {
            root,
            _dir: dir,
            access,
        };
        let engine = setup.engine();
        let a = engine.session("admin");
        for user in ["files", "net", "plain"] {
            a.create_user(user, PASSWORD).unwrap();
        }
        for (user, privilege) in [
            ("files", ServerPrivilege::Files),
            ("net", ServerPrivilege::Network),
        ] {
            a.grant_user(user, Grant::Server { privilege }).unwrap();
        }
        setup
    }

    /// The engine as the server would start it, again after a restart.
    fn engine(&self) -> Engine {
        let data = self.root.join("data");
        let sandbox = Sandbox::new(
            &SandboxConfig {
                folders: vec![self.root.join("shared")],
                hosts: vec!["www.tei-c.org".into()],
                folder_roots: vec![self.root.join("editions")],
                ..SandboxConfig::default()
            },
            &[&data],
        )
        .unwrap();
        Engine::open(&data, self.access.clone())
            .unwrap()
            .with_sandbox(sandbox)
    }

    fn path(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.root.clone(), |p, part| p.join(part))
    }
}

fn run(s: &Session, query: &str) -> Result<String, EngineError> {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    let mut out = Vec::new();
    for item in s.execute(&request, &CancelToken::new())? {
        out.push(String::from_utf8(item?.data).unwrap());
    }
    Ok(out.join(" "))
}

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

fn folder(path: &Path, writable: bool) -> OpenFolder {
    OpenFolder {
        path: path.to_path_buf(),
        writable,
    }
}

#[test]
fn administrators_open_folders_under_a_root() {
    let t = Setup::new();
    let engine = t.engine();
    let admin = engine.session("admin");
    let letters = t.path("editions/letters");
    let a_txt = t.path("editions/letters/a.txt");
    let read = format!("file:read-text('{}')", a_txt.display());

    // Closed until an administrator opens it.
    let files = engine.session("files");
    assert_eq!(code(run(&files, &read)), "file:io-error");
    let list = admin.open_folder(&letters, false).unwrap();
    assert_eq!(list.added_folders, [folder(&letters, false)]);
    assert_eq!(list.folder_roots, [t.path("editions")]);
    assert_eq!(list.fixed_folders, [folder(&t.path("shared"), false)]);
    assert_eq!(run(&files, &read).unwrap(), "letter");

    // Read only: writing needs it opened for writing.
    let write = format!(
        "file:write-text('{}', 'x')",
        t.path("editions/letters/b.txt").display()
    );
    assert_eq!(code(run(&files, &write)), "file:io-error");
    let list = admin.open_folder(&letters, true).unwrap();
    assert_eq!(list.added_folders, [folder(&letters, true)]);
    run(&files, &write).unwrap();
    assert!(t.path("editions/letters/b.txt").exists());

    // Outside every root, the data folder, and folders that do not exist,
    // stay closed.
    for refused in [
        t.path("outside"),
        t.path("data"),
        t.path("editions/nothing"),
        t.path("editions/letters/a.txt"),
    ] {
        assert_eq!(
            code(admin.open_folder(&refused, false)),
            "urdr:RES0003",
            "{}",
            refused.display()
        );
    }
    // A folder of the configuration can be closed only there.
    assert_eq!(code(admin.close_folder(&t.path("shared"))), "urdr:PERM0001");
    assert_eq!(
        code(admin.close_folder(&t.path("editions/export"))),
        "urdr:RES0001"
    );

    // Only administrators change anything.
    assert_eq!(
        code(files.open_folder(&t.path("editions/export"), false)),
        "urdr:PERM0001"
    );
    assert_eq!(code(files.close_folder(&letters)), "urdr:PERM0001");

    let list = admin.close_folder(&letters).unwrap();
    assert!(list.added_folders.is_empty());
    assert_eq!(code(run(&files, &read)), "file:io-error");
}

#[test]
fn administrators_open_hosts() {
    let t = Setup::new();
    let engine = t.engine();
    let admin = engine.session("admin");
    let list = admin.open_host(" *.Example.ORG ").unwrap();
    assert_eq!(list.fixed_hosts, ["www.tei-c.org"]);
    assert_eq!(list.added_hosts, ["*.example.org"]);
    // Adding one listed already changes nothing.
    let list = admin.open_host("*.example.org").unwrap();
    assert_eq!(list.added_hosts, ["*.example.org"]);
    let list = admin.open_host("www.tei-c.org").unwrap();
    assert!(!list.added_hosts.contains(&"www.tei-c.org".to_owned()));
    assert_eq!(code(admin.open_host("a*b")), "urdr:RES0003");
    assert_eq!(code(admin.close_host("www.tei-c.org")), "urdr:PERM0001");
    assert_eq!(code(admin.close_host("other.org")), "urdr:RES0001");
    assert_eq!(
        code(engine.session("net").open_host("other.org")),
        "urdr:PERM0001"
    );
    let list = admin.close_host("*.EXAMPLE.org").unwrap();
    assert!(list.added_hosts.is_empty());
}

#[test]
fn users_see_what_their_grants_cover() {
    let t = Setup::new();
    let engine = t.engine();
    let admin = engine.session("admin");
    admin
        .open_folder(&t.path("editions/letters"), false)
        .unwrap();
    admin.open_host("*.example.org").unwrap();

    let all = admin.sandbox();
    assert_eq!(all.folder_roots.len(), 1);
    assert_eq!(all.added_folders.len(), 1);
    assert_eq!(all.added_hosts.len(), 1);

    let files = engine.session("files").sandbox();
    assert!(files.folder_roots.is_empty());
    assert_eq!(files.fixed_folders, all.fixed_folders);
    assert_eq!(files.added_folders, all.added_folders);
    assert!(files.fixed_hosts.is_empty() && files.added_hosts.is_empty());

    let net = engine.session("net").sandbox();
    assert!(net.folder_roots.is_empty());
    assert!(net.fixed_folders.is_empty() && net.added_folders.is_empty());
    assert_eq!(net.fixed_hosts, all.fixed_hosts);
    assert_eq!(net.added_hosts, all.added_hosts);

    assert_eq!(engine.session("plain").sandbox(), Default::default());
}

#[test]
fn openings_are_kept_across_restarts() {
    let t = Setup::new();
    {
        let engine = t.engine();
        let admin = engine.session("admin");
        admin
            .open_folder(&t.path("editions/letters"), false)
            .unwrap();
        admin.open_folder(&t.path("editions/export"), true).unwrap();
        admin.open_host("*.example.org").unwrap();
    }
    std::fs::remove_dir(t.path("editions/export")).unwrap();

    let engine = t.engine();
    let list = engine.session("admin").sandbox();
    // The folder that no longer exists is left out; the rest is kept.
    assert_eq!(
        list.added_folders,
        [folder(&t.path("editions/letters"), false)]
    );
    assert_eq!(list.added_hosts, ["*.example.org"]);
    let read = format!(
        "file:read-text('{}')",
        t.path("editions/letters/a.txt").display()
    );
    assert_eq!(run(&engine.session("files"), &read).unwrap(), "letter");
    // The data folder holds no database for the kept list.
    assert!(engine.session("admin").databases().unwrap().is_empty());
}
