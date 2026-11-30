//! The query sandbox (P1-21, invariant 15): files, network and processes
//! need both a grant and the server's allow-list, and the server's own
//! folders stay closed.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use urdr_security::access::{AccessControl, AccessError, Grant, ServerPrivilege};
use urdr_security::sandbox::{FileError, Sandbox, SandboxConfig};
use urdr_security::scram::ScramCredential;

const PASSWORD: &str = "a long enough password";

struct Setup {
    _dir: tempfile::TempDir,
    root: PathBuf,
    access: AccessControl,
}

/// `root/open` (allowed, holding `a.xml`), `root/open/data` (the server's
/// own folder, inside the allowed one), `root/closed/b.xml`, and users
/// `none` (no grants), `files` (role with `files`) and `net` (`network`
/// and `processes` as grants of their own).
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for d in ["open/data", "closed"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    for f in ["open/a.xml", "open/data/secret", "closed/b.xml"] {
        fs::write(root.join(f), "<x/>").unwrap();
    }
    let cred = || ScramCredential::new(PASSWORD, 4096).unwrap();
    let access = AccessControl::in_memory(cred());
    for u in ["none", "files", "net"] {
        access.create_user(u, &cred()).unwrap();
    }
    access.create_role("readers").unwrap();
    access
        .grant(
            "readers",
            Grant::Server {
                privilege: ServerPrivilege::Files,
            },
        )
        .unwrap();
    access.add_role("files", "readers").unwrap();
    for p in [ServerPrivilege::Network, ServerPrivilege::Processes] {
        access
            .grant_user("net", Grant::Server { privilege: p })
            .unwrap();
    }
    Setup {
        _dir: dir,
        root,
        access,
    }
}

fn sandbox(s: &Setup, config: SandboxConfig) -> Sandbox {
    Sandbox::new(&config, &[&s.root.join("open/data")]).unwrap()
}

fn denied<T: std::fmt::Debug>(r: Result<T, AccessError>) {
    assert!(matches!(r, Err(AccessError::Denied(_))), "{r:?}");
}

#[test]
fn everything_is_closed_by_default() {
    let s = setup();
    let closed = Sandbox::deny_all();
    assert!(closed.is_closed());
    let file = s.root.join("open/a.xml");
    // Even the administrator, who holds every grant, gets nothing.
    for user in ["admin", "files", "net", "none"] {
        denied(closed.file(&s.access, user, &file));
        denied(closed.host(&s.access, user, "example.org", 443));
        denied(closed.program(&s.access, user, Path::new("/bin/sh")));
    }
}

#[test]
fn files_need_the_grant_and_an_allowed_folder() {
    let s = setup();
    let sb = sandbox(
        &s,
        SandboxConfig {
            folders: vec![s.root.join("open")],
            ..SandboxConfig::default()
        },
    );
    let a = s.root.join("open/a.xml");
    assert_eq!(sb.file(&s.access, "files", &a).unwrap(), a);
    assert_eq!(sb.file(&s.access, "admin", &a).unwrap(), a);
    denied(sb.file(&s.access, "none", &a));
    denied(sb.file(&s.access, "net", &a));
    // Outside the allowed folder, through `..`, or relative.
    denied(sb.file(&s.access, "files", &s.root.join("closed/b.xml")));
    denied(sb.file(&s.access, "files", &s.root.join("open/../closed/b.xml")));
    denied(sb.file(&s.access, "files", Path::new("a.xml")));
    // The server's own folder stays closed inside an allowed one.
    denied(sb.file(&s.access, "files", &s.root.join("open/data/secret")));
    denied(sb.file(&s.access, "admin", &s.root.join("open/data/secret")));
    // A new file resolves through its folder.
    let new = s.root.join("open/new.xml");
    assert_eq!(sb.file(&s.access, "files", &new).unwrap(), new);
    denied(sb.file(&s.access, "files", &s.root.join("closed/new.xml")));
    denied(sb.file(&s.access, "files", &s.root.join("open/missing/new.xml")));
}

#[cfg(unix)]
#[test]
fn links_cannot_leave_an_allowed_folder() {
    let s = setup();
    let sb = sandbox(
        &s,
        SandboxConfig {
            folders: vec![s.root.join("open")],
            ..SandboxConfig::default()
        },
    );
    std::os::unix::fs::symlink(s.root.join("closed"), s.root.join("open/out")).unwrap();
    std::os::unix::fs::symlink(s.root.join("open/data"), s.root.join("open/in")).unwrap();
    denied(sb.file(&s.access, "files", &s.root.join("open/out/b.xml")));
    denied(sb.file(&s.access, "files", &s.root.join("open/out/new.xml")));
    denied(sb.file(&s.access, "files", &s.root.join("open/in/secret")));
}

#[test]
fn hosts_and_programs_need_the_grant_and_the_list() {
    let s = setup();
    let program = std::env::current_exe().unwrap();
    let sb = sandbox(
        &s,
        SandboxConfig {
            hosts: vec!["*.example.org".into(), "api.test:8443".into()],
            programs: vec![program.clone()],
            ..SandboxConfig::default()
        },
    );
    sb.host(&s.access, "net", "www.example.org", 443).unwrap();
    sb.host(&s.access, "net", "api.test", 8443).unwrap();
    denied(sb.host(&s.access, "net", "api.test", 443));
    denied(sb.host(&s.access, "net", "example.com", 443));
    denied(sb.host(&s.access, "files", "www.example.org", 443));
    assert_eq!(
        sb.program(&s.access, "net", &program).unwrap(),
        program.canonicalize().unwrap()
    );
    denied(sb.program(&s.access, "none", &program));
    denied(sb.program(&s.access, "net", &s.root.join("open/a.xml")));
}

#[test]
fn bad_configurations_are_refused() {
    let s = setup();
    let refused = |config: SandboxConfig| {
        let r = Sandbox::new(&config, &[&s.root.join("open/data")]);
        assert!(matches!(r, Err(AccessError::Invalid(_))), "{r:?}");
    };
    refused(SandboxConfig {
        folders: vec![s.root.join("missing")],
        ..SandboxConfig::default()
    });
    refused(SandboxConfig {
        folders: vec![s.root.join("open/data")],
        ..SandboxConfig::default()
    });
    refused(SandboxConfig {
        hosts: vec!["*".into()],
        ..SandboxConfig::default()
    });
    refused(SandboxConfig {
        programs: vec![s.root.join("missing")],
        ..SandboxConfig::default()
    });
}

#[test]
fn a_writable_folder_cannot_remove_the_servers_files_below_it() {
    // `open` is writable and holds the server's own folder `open/data`.
    // Writing inside `data` was always refused; naming `data` itself, or
    // a folder holding it, must be refused too, or a query could delete or
    // move the databases (security review, 30 Nov 2026).
    let s = setup();
    fs::create_dir_all(s.root.join("open/holder/data")).unwrap();
    let open = s.root.join("open");
    let held = s.root.join("open/holder/data");
    let config = SandboxConfig {
        write_folders: vec![open.clone()],
        ..SandboxConfig::default()
    };
    let sandbox = Sandbox::new(&config, &[open.join("data").as_path(), held.as_path()]).unwrap();
    let user = "files";
    for path in [open.join("data"), open.join("holder"), held.clone()] {
        let refused = sandbox.delete(&s.access, user, &path, true);
        assert!(
            matches!(refused, Err(FileError::Denied(_))),
            "{}: {refused:?}",
            path.display()
        );
        let moved = sandbox.rename(&s.access, user, &path, &open.join("moved"));
        assert!(
            matches!(moved, Err(FileError::Denied(_))),
            "{}: {moved:?}",
            path.display()
        );
    }
    // Nothing can replace them: a move onto a folder lands inside it,
    // and a move onto the protected folder itself is refused.
    fs::write(open.join("x.xml"), "<x/>").unwrap();
    let onto = sandbox.rename(&s.access, user, &open.join("x.xml"), &held);
    assert!(matches!(onto, Err(FileError::Denied(_))), "{onto:?}");
    sandbox
        .rename(&s.access, user, &open.join("x.xml"), &open.join("holder"))
        .unwrap();
    assert!(s.root.join("open/holder/x.xml").is_file());
    assert!(s.root.join("open/data/secret").is_file());
    assert!(held.is_dir());
    // The rest of the folder stays writable.
    sandbox
        .write_file(&s.access, user, &open.join("new.xml"), b"<y/>", false)
        .unwrap();
    sandbox
        .delete(&s.access, user, &open.join("a.xml"), false)
        .unwrap();
}
