//! The EXPath File functions that write (`file:write`, `file:append`,
//! `file:create-dir`, `file:delete`, `file:copy`, `file:move` and their
//! relatives) work only in folders the server opens for writing
//! (`--allow-folder-write`), for users with the `files` grant; folders
//! opened with `--allow-folder` stay read-only. Writes happen at once, as
//! the query runs.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, Grant, QueryLimits, QueryRequest, Sandbox,
    SandboxConfig, ScramCredential, ServerPrivilege, Session,
};

const PASSWORD: &str = "a long enough password";

struct Setup {
    root: PathBuf,
    _dir: tempfile::TempDir,
    engine: Engine,
}

impl Setup {
    /// An engine whose sandbox opens `open` for reading and `out` for
    /// writing, next to the closed folder `closed`. User `files` has the
    /// `files` grant, user `plain` has none.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (data, open, out, closed) = (
            root.join("data"),
            root.join("open"),
            root.join("out"),
            root.join("closed"),
        );
        for d in [&data, &open, &out, &closed] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(open.join("notes.txt"), "notes").unwrap();
        std::fs::write(closed.join("secret.xml"), "<secret/>").unwrap();
        let sandbox = Sandbox::new(
            &SandboxConfig {
                folders: vec![open],
                write_folders: vec![out],
                ..SandboxConfig::default()
            },
            &[&data],
        )
        .unwrap();
        let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
        let engine = Engine::open(&data, Arc::new(AccessControl::in_memory(admin)))
            .unwrap()
            .with_limits(QueryLimits::default())
            .with_sandbox(sandbox);
        let a = engine.session("admin");
        for user in ["files", "plain"] {
            a.create_user(user, PASSWORD).unwrap();
        }
        a.grant_user(
            "files",
            Grant::Server {
                privilege: ServerPrivilege::Files,
            },
        )
        .unwrap();
        Setup {
            root,
            _dir: dir,
            engine,
        }
    }

    fn session(&self, user: &str) -> Session {
        self.engine.session(user)
    }

    /// The path of `rel` under the temporary folder.
    fn path(&self, rel: &str) -> PathBuf {
        let mut p = self.root.clone();
        for part in rel.split('/').filter(|s| !s.is_empty()) {
            p.push(part);
        }
        p
    }

    /// The path of `rel`, as query text.
    fn q(&self, rel: &str) -> String {
        self.path(rel).to_string_lossy().into_owned()
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap()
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

fn code(r: Result<String, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

const NL: &str = if cfg!(windows) { "\r\n" } else { "\n" };

#[test]
fn writes_in_writable_folders() {
    let t = Setup::new();
    let s = t.session("files");
    let ok = |query: String| assert_eq!(run(&s, &query).unwrap(), "", "{query}");
    let a = t.q("out/a.txt");
    ok(format!("file:write-text('{a}', 'one')"));
    ok(format!("file:append-text('{a}', ' two')"));
    assert_eq!(t.read("out/a.txt"), "one two");
    let lines = t.q("out/lines.txt");
    ok(format!("file:write-text-lines('{lines}', ('a', 'b'))"));
    assert_eq!(t.read("out/lines.txt"), format!("a{NL}b{NL}"));
    let x = t.q("out/x.xml");
    ok(format!("file:write('{x}', <a n='1'>é</a>)"));
    assert_eq!(t.read("out/x.xml"), "<a n=\"1\">é</a>");
    let j = t.q("out/x.json");
    ok(format!(
        "file:write('{j}', map {{ 'k': 1 }}, map {{ 'method': 'json' }})"
    ));
    assert_eq!(t.read("out/x.json"), r#"{"k":1}"#);
    let latin = t.q("out/latin.txt");
    ok(format!("file:write-text('{latin}', 'é', 'ISO-8859-1')"));
    assert_eq!(std::fs::read(t.path("out/latin.txt")).unwrap(), [0xE9]);
    let bin = t.q("out/b.bin");
    ok(format!("file:write-binary('{bin}', xs:hexBinary('0102'))"));
    ok(format!(
        "file:append-binary('{bin}', xs:base64Binary('Aw=='))"
    ));
    assert_eq!(std::fs::read(t.path("out/b.bin")).unwrap(), [1, 2, 3]);
    // Folders, copies, moves and deletes.
    let deep = t.q("out/a/b/c");
    ok(format!("file:create-dir('{deep}')"));
    ok(format!("file:create-dir('{deep}')"));
    assert!(t.path("out/a/b/c").is_dir());
    ok(format!("file:copy('{a}', '{deep}')"));
    assert_eq!(t.read("out/a/b/c/a.txt"), "one two");
    let tree = t.q("out/a");
    let copy = t.q("out/copy");
    ok(format!("file:copy('{tree}', '{copy}')"));
    assert_eq!(t.read("out/copy/b/c/a.txt"), "one two");
    let moved = t.q("out/moved.txt");
    ok(format!("file:move('{a}', '{moved}')"));
    assert!(!t.path("out/a.txt").exists());
    assert_eq!(t.read("out/moved.txt"), "one two");
    ok(format!("file:delete('{moved}')"));
    assert!(!t.path("out/moved.txt").exists());
    ok(format!("file:delete('{tree}', true())"));
    assert!(!t.path("out/a").exists());
    // Reading the folder opened for writing works too.
    assert_eq!(
        run(
            &s,
            &format!("string-join(file:read-text-lines('{lines}'), ',')")
        )
        .unwrap(),
        "a,b"
    );
    // A file read from an open folder copies into a writable one.
    let notes = t.q("open/notes.txt");
    let out = t.q("out");
    ok(format!("file:copy('{notes}', '{out}')"));
    assert_eq!(t.read("out/notes.txt"), "notes");
}

#[test]
fn writes_happen_at_once() {
    let t = Setup::new();
    let s = t.session("files");
    let a = t.q("out/a.txt");
    assert!(run(&s, &format!("file:write-text('{a}', 'kept'), error()")).is_err());
    assert_eq!(t.read("out/a.txt"), "kept");
    let b = t.q("out/b.txt");
    assert_eq!(
        run(
            &s,
            &format!("let $w := file:write-text('{b}', 'b') return 1")
        )
        .unwrap(),
        "1"
    );
    assert_eq!(t.read("out/b.txt"), "b");
}

#[test]
fn read_only_folders_refuse_writes() {
    let t = Setup::new();
    let s = t.session("files");
    let notes = t.q("open/notes.txt");
    let new = t.q("open/new.txt");
    let secret = t.q("closed/secret.xml");
    for query in [
        format!("file:write-text('{notes}', 'changed')"),
        format!("file:append-text('{notes}', 'changed')"),
        format!("file:write-text('{new}', 'new')"),
        format!("file:delete('{notes}')"),
        format!("file:create-dir('{}')", t.q("open/sub")),
        format!("file:move('{notes}', '{}')", t.q("out/notes.txt")),
        format!("file:copy('{}', '{}')", t.q("out"), t.q("open/copy")),
        format!("file:write-text('{secret}', 'changed')"),
        format!("file:write-text('{}', 'x')", t.q("closed/new.txt")),
        format!("file:write-text('{}', 'x')", t.q("data/x.txt")),
    ] {
        assert_eq!(code(run(&s, &query)), "file:io-error", "{query}");
    }
    assert_eq!(t.read("open/notes.txt"), "notes");
    assert!(!t.path("open/new.txt").exists());
    assert!(!t.path("open/sub").exists());
    assert_eq!(t.read("closed/secret.xml"), "<secret/>");
    // Without the grant, not even the writable folder.
    let plain = t.session("plain");
    let a = t.q("out/a.txt");
    assert_eq!(
        code(run(&plain, &format!("file:write-text('{a}', 'x')"))),
        "file:io-error"
    );
    assert!(!t.path("out/a.txt").exists());
}

#[test]
fn gives_the_modules_error_codes() {
    let t = Setup::new();
    let s = t.session("files");
    std::fs::create_dir_all(t.path("out/full/sub")).unwrap();
    std::fs::write(t.path("out/file"), "f").unwrap();
    let cases = [
        (
            format!("file:write-text('{}', 'x')", t.q("out/missing/a.txt")),
            "file:no-dir",
        ),
        (
            format!("file:write-text('{}', 'x')", t.q("out/full")),
            "file:is-dir",
        ),
        (
            format!("file:delete('{}')", t.q("out/missing")),
            "file:not-found",
        ),
        (format!("file:delete('{}')", t.q("out/full")), "file:is-dir"),
        (
            format!("file:create-dir('{}')", t.q("out/file/sub")),
            "file:exists",
        ),
        (
            format!("file:move('{}', '{}')", t.q("out/missing"), t.q("out/b")),
            "file:not-found",
        ),
        (
            format!("file:copy('{}', '{}')", t.q("out/missing"), t.q("out/b")),
            "file:not-found",
        ),
        (
            format!(
                "file:copy('{}', '{}')",
                t.q("out/full"),
                t.q("out/full/sub")
            ),
            "file:io-error",
        ),
        (
            format!("file:write-text('{}', 'x', 'no-such')", t.q("out/a.txt")),
            "file:unknown-encoding",
        ),
        (
            format!("file:write-text('{}', 'ř', 'ISO-8859-1')", t.q("out/a.txt")),
            "file:io-error",
        ),
        (
            "file:write-text('a.txt', 'x')".to_owned(),
            "file:is-relative",
        ),
    ];
    for (query, expected) in cases {
        let got = run(&s, &query);
        assert!(got.is_err(), "{query} gave {got:?}");
        assert_eq!(code(got), expected, "{query}");
    }
}

#[cfg(unix)]
#[test]
fn links_lead_no_write_out_of_the_folder() {
    let t = Setup::new();
    let s = t.session("files");
    std::os::unix::fs::symlink(t.path("closed"), t.path("out/dir")).unwrap();
    std::os::unix::fs::symlink(t.path("closed/secret.xml"), t.path("out/file")).unwrap();
    for query in [
        format!("file:write-text('{}', 'x')", t.q("out/dir/secret.xml")),
        format!("file:write-text('{}', 'x')", t.q("out/dir/new.xml")),
        format!("file:write-text('{}', 'x')", t.q("out/file")),
        format!("file:append-text('{}', 'x')", t.q("out/file")),
    ] {
        assert_eq!(code(run(&s, &query)), "file:io-error", "{query}");
    }
    assert_eq!(t.read("closed/secret.xml"), "<secret/>");
    assert!(!t.path("closed/new.xml").exists());
    // Deleting a link deletes the link, not what it points to.
    run(&s, &format!("file:delete('{}')", t.q("out/file"))).unwrap();
    run(&s, &format!("file:delete('{}', true())", t.q("out/dir"))).unwrap();
    assert_eq!(t.read("closed/secret.xml"), "<secret/>");
    assert!(!t.path("out/file").exists());
}
