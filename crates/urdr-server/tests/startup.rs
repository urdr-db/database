//! The `urdr` binary's start-up, as an administrator runs it: `urdr init`
//! with and without a password, `urdr serve` reading `urdr.toml` with
//! command-line flags winning over it, the settings that only the binary
//! wires up (request log file, metrics listener), refusals of a bad
//! configuration, and a clean stop on Ctrl-C.
//!
//! `config::load` has its own unit tests; these check that what it returns
//! reaches the running server.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const PASSWORD: &str = "correct horse battery";
const URDR: &str = env!("CARGO_BIN_EXE_urdr");

fn free_addr() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

fn init(data: &Path) -> Output {
    Command::new(URDR)
        .args(["init", "--data-dir"])
        .arg(data)
        .arg("--self-signed")
        .env("URDR_ADMIN_PASSWORD", PASSWORD)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `urdr serve`, stopped when dropped; its standard output and error go
/// to `log`.
struct Served {
    child: Child,
    log: PathBuf,
}

impl Served {
    fn start(data: &Path, log: PathBuf, args: &[&str]) -> Served {
        let file = std::fs::File::create(&log).unwrap();
        let child = Command::new(URDR)
            .args(["serve", "--data-dir"])
            .arg(data)
            .args(args)
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        Served { child, log }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Waits until the log says the server listens on `addr`.
    fn wait_listening(&mut self, addr: SocketAddr) {
        self.wait_logged(&format!("listening on {addr}"));
    }

    /// Waits until the log has `line`: the lines the server writes after
    /// it listens may not be in the file yet when it says so.
    fn wait_logged(&mut self, line: &str) {
        let start = Instant::now();
        while !self.log().contains(line) {
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!("the server exited with {status}: {}", self.log());
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the server did not log {line:?}: {}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Sends `signal` and waits for the server to end by itself, with a
    /// zero exit code. Returns how long that took.
    #[cfg(unix)]
    fn stop(&mut self, signal: &str) -> Duration {
        let start = Instant::now();
        let sent = Command::new("kill")
            .args([signal, &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "the server did not stop: {}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(status.success(), "exit status {status}: {}", self.log());
        start.elapsed()
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Runs `urdr serve` that is expected to refuse to start, and returns what
/// it printed.
fn refused(data: &Path, args: &[&str]) -> String {
    let mut child = Command::new(URDR)
        .args(["serve", "--data-dir"])
        .arg(data)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            panic!("the server started although it should have refused");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "the server exited successfully");
    format!("{}{}", text(&out.stdout), text(&out.stderr))
}

/// GET over plain HTTP; returns the whole response.
fn http_get(addr: SocketAddr, path: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn init_takes_the_password_from_the_environment_and_runs_once() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");

    let first = init(&data);
    assert!(first.status.success(), "urdr init: {first:?}");
    let said = text(&first.stdout);
    assert!(said.contains("password from URDR_ADMIN_PASSWORD"), "{said}");
    assert!(said.contains("self-signed certificate"), "{said}");
    assert!(data.join("tls").join("server.crt").is_file());
    assert!(
        !data
            .join("security")
            .join("initial-admin-password")
            .exists()
    );

    // A second init refuses to overwrite the directory...
    let again = init(&data);
    assert!(!again.status.success(), "a second urdr init succeeded");

    // ...unless asked to accept one that exists, as containers do.
    let exists_ok = Command::new(URDR)
        .args(["init", "--exists-ok", "--data-dir"])
        .arg(&data)
        .output()
        .unwrap();
    assert!(
        exists_ok.status.success(),
        "urdr init --exists-ok: {exists_ok:?}"
    );
    assert!(text(&exists_ok.stdout).contains("already initialized"));
}

#[test]
fn init_without_a_password_writes_one_to_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    // An empty variable counts as unset, as a container passes it on.
    let out = Command::new(URDR)
        .args(["init", "--data-dir"])
        .arg(&data)
        .env("URDR_ADMIN_PASSWORD", "")
        .output()
        .unwrap();
    assert!(out.status.success(), "urdr init: {out:?}");
    let file = data.join("security").join("initial-admin-password");
    assert!(
        text(&out.stdout).contains("generated a password"),
        "{out:?}"
    );
    let password = std::fs::read_to_string(&file).unwrap();
    assert!(password.trim().len() >= 16, "short generated password");
    assert!(
        !data.join("tls").exists(),
        "a certificate without --self-signed"
    );
}

#[test]
fn serve_reads_the_configuration_file_and_flags_win() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());

    let file_listen = free_addr();
    let flag_listen = free_addr();
    let metrics = free_addr();
    std::fs::write(
        data.join("urdr.toml"),
        format!(
            r#"listen = "{file_listen}"

[limits]
query_time = "90s"
running_queries = 7
document_size = "64MiB"

[log]
file = "requests.jsonl"
keep = 250

[metrics]
listen = "{metrics}"
"#
        ),
    )
    .unwrap();

    let mut served = Served::start(
        &data,
        dir.path().join("server.log"),
        &[
            "--listen",
            &flag_listen.to_string(),
            "--max-running-queries",
            "3",
        ],
    );
    // The flag's address wins over the file's.
    served.wait_listening(flag_listen);
    // The metrics address is the last line of the start.
    served.wait_logged(&format!("metrics: http://{metrics}/metrics"));
    let log = served.log();
    assert!(
        !log.contains(&format!("listening on {file_listen}")),
        "{log}"
    );

    // File settings without a flag are used; the flag wins where given.
    assert!(log.contains("time 90 s, 3 running at once"), "{log}");
    assert!(log.contains("documents up to 64 MiB"), "{log}");
    assert!(log.contains("250 log entries kept in memory"), "{log}");
    assert!(log.contains("configuration: "), "{log}");

    // The request log file is relative to the configuration file.
    let requests = data.join("requests.jsonl");
    assert!(
        log.contains(&format!("also written to {}", requests.display())),
        "{log}"
    );
    assert!(requests.exists(), "request log file not created");

    // Metrics are served without TLS on their own address.
    assert!(
        log.contains(&format!("metrics: http://{metrics}/metrics")),
        "{log}"
    );
    let response = http_get(metrics, "/metrics");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("urdr_"), "{response}");
}

#[test]
fn serve_with_an_explicit_configuration_file() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let listen = free_addr();
    let config = dir.path().join("elsewhere.toml");
    std::fs::write(
        &config,
        format!("listen = \"{listen}\"\n\n[limits]\nquery_memory = \"0\"\n"),
    )
    .unwrap();
    let mut served = Served::start(
        &data,
        dir.path().join("server.log"),
        &["--config", config.to_str().unwrap()],
    );
    served.wait_listening(listen);
    served.wait_logged("query limits: memory none");
    let log = served.log();
    // The memory all queries share is said too, and that one query
    // without a limit of its own can take all of it.
    assert!(log.contains("for all together"), "{log}");
    assert!(log.contains("a query alone can use up"), "{log}");
    assert!(
        log.contains(&format!("configuration: {}", config.display())),
        "{log}"
    );
}

#[test]
fn serve_refuses_a_misspelled_setting() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    std::fs::write(data.join("urdr.toml"), "[limits]\nquery_mem = \"1GiB\"\n").unwrap();
    let said = refused(&data, &["--listen", &free_addr().to_string()]);
    assert!(said.contains("urdr.toml"), "{said}");
    assert!(said.contains("query_mem"), "{said}");
}

#[test]
fn serve_refuses_a_bad_value_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    std::fs::write(data.join("urdr.toml"), "listen = \"not an address\"\n").unwrap();
    let said = refused(&data, &[]);
    assert!(said.contains("listen"), "{said}");
}

#[test]
fn serve_refuses_a_missing_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let missing = dir.path().join("no-such.crt");
    let said = refused(
        &data,
        &[
            "--listen",
            &free_addr().to_string(),
            "--cert",
            missing.to_str().unwrap(),
        ],
    );
    assert!(said.contains("no-such.crt"), "{said}");
}

#[test]
fn serve_refuses_an_uninitialized_data_directory() {
    let dir = tempfile::tempdir().unwrap();
    let said = refused(
        &dir.path().join("never-initialized"),
        &["--listen", &free_addr().to_string()],
    );
    assert!(said.contains("is not initialized"), "{said}");
    assert!(said.contains("urdr init --data-dir"), "{said}");
}

/// A second server on the same data directory is refused before it opens a
/// database, even on the first one's address, where it used to change the
/// databases and only then find the port taken. The lock ends with the
/// first server, also when that is killed.
#[test]
fn serve_refuses_a_data_directory_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let first = free_addr();
    let mut served = Served::start(
        &data,
        dir.path().join("first.log"),
        &["--listen", &first.to_string()],
    );
    served.wait_listening(first);
    for listen in [first, free_addr()] {
        let said = refused(&data, &["--listen", &listen.to_string()]);
        assert!(said.contains("already in use by another urdr"), "{said}");
    }
    // Killed, not stopped.
    drop(served);
    let next = free_addr();
    let mut served = Served::start(
        &data,
        dir.path().join("next.log"),
        &["--listen", &next.to_string()],
    );
    served.wait_listening(next);
}

/// A database that cannot be opened is reported in the log, and the server
/// starts with the others.
#[test]
fn serve_starts_beside_a_damaged_database() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let broken = data.join("databases/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("data.urdr"), b"not a database").unwrap();
    let listen = free_addr();
    let metrics = free_addr();
    let mut served = Served::start(
        &data,
        dir.path().join("server.log"),
        &[
            "--listen",
            &listen.to_string(),
            "--metrics-listen",
            &metrics.to_string(),
        ],
    );
    served.wait_listening(listen);
    served.wait_logged(&format!("metrics: http://{metrics}/metrics"));
    let log = served.log();
    assert!(
        log.contains("ERROR database broken is unavailable"),
        "{log}"
    );
    let page = http_get(metrics, "/metrics");
    assert!(
        page.contains("urdr_database_writable{database=\"broken\"} 0"),
        "{page}"
    );
    for metric in [
        "urdr_disk_free_bytes{folder=\"databases\"} ",
        "urdr_disk_free_bytes{folder=\"backups\"} ",
    ] {
        assert!(page.contains(metric), "{page}");
    }
}

/// Ctrl-C stops the server cleanly, with a log line and a zero exit code.
#[cfg(unix)]
#[test]
fn serve_stops_cleanly_on_interrupt() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let listen = free_addr();
    let mut served = Served::start(
        &data,
        dir.path().join("server.log"),
        &["--listen", &listen.to_string()],
    );
    served.wait_listening(listen);
    served.stop("-INT");
    assert!(served.log().contains("shutting down"), "{}", served.log());
}

/// `docker stop` kills the server after 10 s, so a query that runs must not
/// hold it up: it is cancelled, and the databases are closed as usual.
#[cfg(unix)]
#[test]
fn serve_stops_promptly_while_a_query_runs() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let listen = free_addr();
    let mut served = Served::start(
        &data,
        dir.path().join("server.log"),
        &["--listen", &listen.to_string()],
    );
    served.wait_listening(listen);
    let mut client = Command::new(URDR)
        .args(["shell", "--server-name", "localhost", "--host"])
        .arg(listen.to_string())
        .arg("--ca")
        .arg(data.join("tls/server.crt"))
        .args(["-c", "sum(for $i in 1 to 100000000000 return $i mod 7)"])
        .env("URDR_PASSWORD", PASSWORD)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Long enough to log in and begin the query, which runs for hours.
    std::thread::sleep(Duration::from_secs(2));
    if client.try_wait().unwrap().is_some() {
        let out = client.wait_with_output().unwrap();
        panic!("the query ended: {}", text(&out.stderr));
    }
    let took = served.stop("-TERM");
    let _ = client.kill();
    let _ = client.wait();
    assert!(took < Duration::from_secs(10), "stopping took {took:?}");
}

#[test]
fn serve_runs_the_backup_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    std::fs::create_dir(data.join("nas")).unwrap();
    let listen = free_addr();
    let metrics = free_addr();
    // The first backup at the current minute runs at once; near the end
    // of a minute, wait for the next, so the server starts within it.
    let mut now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    if now % 60 >= 45 {
        std::thread::sleep(Duration::from_secs(61 - now % 60));
        now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
    }
    let at = format!("{:02}:{:02}", now % 86_400 / 3600, now % 3600 / 60);
    std::fs::write(
        data.join("urdr.toml"),
        format!(
            r#"listen = "{listen}"

[backups]
folder = "nas"
every = "24h"
at = "{at}"
keep = 3
databases = ["missing"]

[metrics]
listen = "{metrics}"
"#
        ),
    )
    .unwrap();
    let mut served = Served::start(&data, dir.path().join("server.log"), &[]);
    served.wait_listening(listen);
    served.wait_logged(&format!("backups: kept in {}", data.join("nas").display()));
    served.wait_logged(&format!(
        "backups: missing every 24 h, the first at {at}, keeping 3 scheduled ones of each"
    ));
    served.wait_logged(&format!("metrics: http://{metrics}/metrics"));
    // The first run: a database that does not exist fails, and says so.
    let start = Instant::now();
    while !served.log().contains("scheduled backup of missing failed") {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "no scheduled backup: {}",
            served.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let response = http_get(metrics, "/metrics");
    assert!(
        response
            .contains("urdr_scheduled_backups_total{database=\"missing\",outcome=\"failed\"} 1"),
        "{response}"
    );
}

#[test]
fn serve_refuses_a_backup_schedule_without_its_interval() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let out = refused(&data, &["--backup-at", "03:00"]);
    assert!(out.contains("backups.every"), "{out}");
    let out = refused(&data, &["--backup-every", "10s"]);
    assert!(out.contains("at least 1m"), "{out}");
    // A backups folder that was set must be there: an unmounted share.
    let out = refused(&data, &["--backups-folder", "/nonexistent/urdr-nas"]);
    assert!(out.contains("does not exist"), "{out}");
}

/// `urdr verify-backups` says what it found and fails if a backup changed.
#[test]
fn verify_backups_finds_a_damaged_one() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(init(&data).status.success());
    let verify = |args: &[&str]| {
        let out = Command::new(URDR)
            .args(["verify-backups", "--data-dir"])
            .arg(&data)
            .args(args)
            .output()
            .unwrap();
        (out.status.success(), text(&out.stdout), text(&out.stderr))
    };
    {
        let admin = urdr_security::scram::ScramCredential::new(PASSWORD, 4096).unwrap();
        let access = urdr_security::access::AccessControl::in_memory(admin);
        let engine = urdr_engine::Engine::open(data.join("databases"), std::sync::Arc::new(access))
            .unwrap()
            .with_backups(data.join("backups"))
            .unwrap();
        let admin = engine.session("admin");
        for database in ["dict", "letters"] {
            admin.create_database(database).unwrap();
            admin.backup_database(database).unwrap();
        }
    }
    let (ok, said, _) = verify(&[]);
    assert!(ok, "{said}");
    assert_eq!(said.matches(": whole").count(), 2, "{said}");
    assert!(said.contains("2 backups: 0 damaged, 0 without checksums"));

    let backup = std::fs::read_dir(data.join("backups/dict"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = backup.join("database/data.urdr");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[100] ^= 1;
    std::fs::write(&file, bytes).unwrap();
    let (ok, said, failed) = verify(&[]);
    assert!(!ok, "{said}");
    assert!(said.contains("DAMAGED: its file data.urdr"), "{said}");
    assert!(failed.contains("1 of 2 backups are damaged"), "{failed}");
    assert!(verify(&["letters"]).0);
}
