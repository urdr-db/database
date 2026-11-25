//! The EXPath File functions read and list only what the server opens
//! (P1-21, architecture invariant 15): `file:exists`, `file:list`,
//! `file:read-text` and their relatives need the `files` grant and a path
//! inside an opened folder, and give the module's own error codes. The
//! path functions touch no file and need no grant.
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
    /// An engine whose sandbox opens the folder `open`, next to the closed
    /// folder `closed`. User `files` has the `files` grant, user `plain`
    /// has none.
    fn new(limits: QueryLimits) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (data, open, closed) = (root.join("data"), root.join("open"), root.join("closed"));
        for d in [&data, &open, &closed, &open.join("letters/1771")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(open.join("notes.txt"), "first\r\nsecond\n").unwrap();
        std::fs::write(open.join("bytes.bin"), [0u8, 1, 2, 3, 4, 5]).unwrap();
        std::fs::write(open.join("latin.txt"), [b'c', 0xE9, b'!']).unwrap();
        std::fs::write(open.join("letters/a.xml"), "<a/>").unwrap();
        std::fs::write(open.join("letters/1771/b.xml"), "<b/>").unwrap();
        std::fs::write(open.join("letters/1771/notes.txt"), "n").unwrap();
        std::fs::write(closed.join("secret.xml"), "<secret/>").unwrap();
        let sandbox = Sandbox::new(
            &SandboxConfig {
                folders: vec![open],
                ..SandboxConfig::default()
            },
            &[&data],
        )
        .unwrap();
        let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
        let engine = Engine::open(&data, Arc::new(AccessControl::in_memory(admin)))
            .unwrap()
            .with_limits(limits)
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

    /// The native path of `rel` under the temporary folder.
    fn path(&self, rel: &str) -> String {
        let mut p = self.root.clone();
        for part in rel.split('/').filter(|s| !s.is_empty()) {
            p.push(part);
        }
        let mut text = p.to_string_lossy().into_owned();
        if rel.ends_with('/') {
            text.push(std::path::MAIN_SEPARATOR);
        }
        text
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

const SEP: char = std::path::MAIN_SEPARATOR;

#[test]
fn reads_and_lists_open_folders() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("files");
    let notes = t.path("open/notes.txt");
    let letters = t.path("open/letters");
    let q = |query: String| run(&s, &query).unwrap();
    assert_eq!(q(format!("file:exists('{notes}')")), "true");
    assert_eq!(q(format!("file:is-file('{notes}')")), "true");
    assert_eq!(q(format!("file:is-dir('{letters}')")), "true");
    assert_eq!(q(format!("file:is-file('{letters}')")), "false");
    let missing = t.path("open/nothing.txt");
    assert_eq!(q(format!("file:exists('{missing}')")), "false");
    assert_eq!(q(format!("file:size('{notes}')")), "14");
    assert_eq!(q(format!("file:size('{letters}')")), "0");
    assert_eq!(
        q(format!(
            "file:last-modified('{notes}') instance of xs:dateTime"
        )),
        "true"
    );
    assert_eq!(
        q(format!(
            "file:read-text('{notes}') eq 'first&#13;&#10;second&#10;'"
        )),
        "true"
    );
    assert_eq!(
        q(format!("string-join(file:read-text-lines('{notes}'), '|')")),
        "first|second"
    );
    let bytes = t.path("open/bytes.bin");
    assert_eq!(
        q(format!("string(xs:hexBinary(file:read-binary('{bytes}')))")),
        "000102030405"
    );
    assert_eq!(
        q(format!(
            "string(xs:hexBinary(file:read-binary('{bytes}', 2, 3)))"
        )),
        "020304"
    );
    assert_eq!(
        q(format!(
            "string(xs:hexBinary(file:read-binary('{bytes}', 4)))"
        )),
        "0405"
    );
    let latin = t.path("open/latin.txt");
    assert_eq!(q(format!("file:read-text('{latin}', 'ISO-8859-1')")), "cé!");
    assert_eq!(
        q(format!("file:read-text('{latin}', 'UTF-8', true())")),
        "c\u{FFFD}!"
    );
    // A file: URI works as well as a path.
    let uri = q(format!("file:path-to-uri('{notes}')"));
    assert!(uri.starts_with("file:///"), "{uri}");
    assert_eq!(q(format!("file:size('{uri}')")), "14");
    // Lists are sorted, folders end with the separator.
    assert_eq!(
        q(format!("string-join(file:list('{letters}'), ' ')")),
        format!("1771{SEP} a.xml")
    );
    assert_eq!(
        q(format!("string-join(file:list('{letters}', true()), ' ')")),
        format!("1771{SEP} 1771{SEP}b.xml 1771{SEP}notes.txt a.xml")
    );
    assert_eq!(
        q(format!(
            "string-join(file:list('{letters}', true(), '*.xml'), ' ')"
        )),
        format!("1771{SEP}b.xml a.xml")
    );
    assert_eq!(
        q(format!("string-join(file:children('{letters}'), ' ')")),
        format!(
            "{} {}",
            t.path("open/letters/1771/"),
            t.path("open/letters/a.xml")
        )
    );
    assert_eq!(q(format!("count(file:descendants('{letters}'))")), "4");
    // `..` is taken out.
    let roundabout = t.path("open/letters/../notes.txt");
    assert_eq!(q(format!("file:path-to-native('{roundabout}')")), notes);
    assert_eq!(
        q(format!("file:path-to-native('{letters}')")),
        t.path("open/letters/")
    );
}

#[test]
fn needs_the_files_grant() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("plain");
    let notes = t.path("open/notes.txt");
    assert_eq!(
        code(run(&s, &format!("file:exists('{notes}')"))),
        "file:io-error"
    );
    assert_eq!(
        code(run(&s, &format!("file:read-text('{notes}')"))),
        "file:io-error"
    );
    // The error can be caught by its code.
    assert_eq!(
        run(
            &s,
            &format!("try {{ file:exists('{notes}') }} catch file:io-error {{ 'caught' }}")
        )
        .unwrap(),
        "caught"
    );
    // The path functions touch no file.
    assert_eq!(
        run(&s, &format!("file:name('{notes}')")).unwrap(),
        "notes.txt"
    );
    assert_eq!(
        run(&s, &format!("file:parent('{notes}')")).unwrap(),
        t.path("open/")
    );
    assert_eq!(
        run(&s, &format!("file:resolve-path('a.xml', '{notes}')")).unwrap(),
        t.path("open/a.xml")
    );
    assert_eq!(
        run(
            &s,
            &format!(
                "file:resolve-path('../a.xml', '{}')",
                t.path("open/letters/")
            )
        )
        .unwrap(),
        t.path("open/a.xml")
    );
    assert_eq!(run(&s, "file:dir-separator()").unwrap(), SEP.to_string());
}

#[test]
fn reaches_nothing_outside_the_open_folders() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("files");
    for rel in [
        "closed/secret.xml",
        "closed/nothing.xml",
        "closed",
        "open/../closed/secret.xml",
        "data",
    ] {
        let p = t.path(rel);
        assert_eq!(
            code(run(&s, &format!("file:exists('{p}')"))),
            "file:io-error",
            "{rel}"
        );
    }
    let closed = t.path("closed");
    assert_eq!(
        code(run(&s, &format!("file:list('{closed}')"))),
        "file:io-error"
    );
    let secret = t.path("closed/secret.xml");
    assert_eq!(
        code(run(&s, &format!("file:read-text('{secret}')"))),
        "file:io-error"
    );
}

#[test]
fn gives_the_modules_error_codes() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("files");
    let missing = t.path("open/nothing.txt");
    let letters = t.path("open/letters");
    let notes = t.path("open/notes.txt");
    let bytes = t.path("open/bytes.bin");
    let cases = [
        (format!("file:read-text('{missing}')"), "file:not-found"),
        (format!("file:size('{missing}')"), "file:not-found"),
        (format!("file:read-text('{letters}')"), "file:is-dir"),
        (format!("file:list('{notes}')"), "file:no-dir"),
        (format!("file:list('{missing}')"), "file:no-dir"),
        ("file:exists('notes.txt')".to_owned(), "file:is-relative"),
        (
            format!("file:read-text('{notes}', 'no-such-encoding')"),
            "file:unknown-encoding",
        ),
        (
            format!("file:read-binary('{bytes}', 7)"),
            "file:out-of-range",
        ),
        (
            format!("file:read-binary('{bytes}', 2, 5)"),
            "file:out-of-range",
        ),
        (
            format!("file:read-binary('{bytes}', -1)"),
            "file:out-of-range",
        ),
        (
            format!("file:read-text('{}')", t.path("open/latin.txt")),
            "file:io-error",
        ),
    ];
    for (query, expected) in cases {
        assert_eq!(code(run(&s, &query)), expected, "{query}");
    }
    assert_eq!(
        run(
            &s,
            &format!("try {{ file:read-text('{missing}') }} catch * {{ string($err:code) }}")
        )
        .unwrap(),
        "file:not-found"
    );
}

#[test]
fn files_over_the_memory_limit_are_refused() {
    let t = Setup::new(QueryLimits {
        memory: Some(4096),
        ..QueryLimits::default()
    });
    let big = t.path("open/big.txt");
    std::fs::write(&big, "x".repeat(10_000)).unwrap();
    let s = t.session("files");
    assert_eq!(
        code(run(&s, &format!("file:read-text('{big}')"))),
        "urdr:LIMT0001"
    );
}

#[cfg(unix)]
#[test]
fn links_lead_only_where_queries_may_go() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("files");
    std::os::unix::fs::symlink(t.path("closed"), t.path("open/out")).unwrap();
    std::os::unix::fs::symlink(t.path("open/letters"), t.path("open/in")).unwrap();
    // A link to a folder that is open is listed, and not gone into again
    // when listing everything; a link out is left out.
    let open = t.path("open");
    let listed = run(&s, &format!("string-join(file:list('{open}'), ' ')")).unwrap();
    assert_eq!(listed, "bytes.bin in/ latin.txt letters/ notes.txt");
    let all = run(&s, &format!("count(file:list('{open}', true()))")).unwrap();
    assert_eq!(all, "9");
    let out = t.path("open/out/secret.xml");
    assert_eq!(
        code(run(&s, &format!("file:exists('{out}')"))),
        "file:io-error"
    );
    let inside = t.path("open/in/a.xml");
    assert_eq!(
        run(&s, &format!("file:read-text('{inside}') eq '<a/>'")).unwrap(),
        "true"
    );
}
