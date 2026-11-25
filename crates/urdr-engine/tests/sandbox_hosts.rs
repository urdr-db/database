//! Queries fetch documents from the hosts the server opens (P1-21,
//! architecture invariant 15): `fn:doc`, `fn:unparsed-text` and
//! `fn:json-doc` on `http:` and `https:` URIs, only with the `network`
//! grant, only from an opened host, and plain `http:` only from a host the
//! server lists as `http://name`. Served here by a small local server.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, Grant, QueryLimits, QueryRequest, Sandbox,
    SandboxConfig, ScramCredential, ServerPrivilege, Session,
};

const PASSWORD: &str = "a long enough password";

/// Starts a server on 127.0.0.1 that answers a few paths, and returns its
/// port. It runs until the test program ends.
fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            // Skip the headers.
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
            }
            let path = line.split(' ').nth(1).unwrap_or("/").to_owned();
            let big = "x".repeat(100 << 10);
            let (status, extra, body): (&str, String, &str) = match path.as_str() {
                "/a.xml" => ("200 OK", String::new(), "<a><b>one</b><b>two</b></a>"),
                "/notes.txt" => ("200 OK", String::new(), "first\nsecond\n"),
                "/data.json" => ("200 OK", String::new(), r#"{"name": "Urðr"}"#),
                "/big.txt" => ("200 OK", String::new(), &big),
                "/in" => ("302 Found", "Location: /a.xml\r\n".to_owned(), ""),
                // localhost is not on the list, 127.0.0.1 is.
                "/out" => (
                    "302 Found",
                    format!("Location: http://localhost:{port}/a.xml\r\n"),
                    "",
                ),
                _ => ("404 Not Found", String::new(), ""),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

/// An engine whose sandbox opens `hosts`. User `net` has the `network`
/// grant, user `plain` has none.
fn open(hosts: Vec<String>, limits: QueryLimits) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let sandbox = Sandbox::new(
        &SandboxConfig {
            hosts,
            ..SandboxConfig::default()
        },
        &[],
    )
    .unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .with_limits(limits)
        .with_sandbox(sandbox);
    let a = engine.session("admin");
    for user in ["net", "plain"] {
        a.create_user(user, PASSWORD).unwrap();
    }
    a.grant_user(
        "net",
        Grant::Server {
            privilege: ServerPrivilege::Network,
        },
    )
    .unwrap();
    (dir, engine)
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

#[test]
fn fetches_from_an_open_host() {
    let port = serve();
    let (_dir, engine) = open(
        vec![format!("http://127.0.0.1:{port}")],
        QueryLimits::default(),
    );
    let s = engine.session("net");
    let base = format!("http://127.0.0.1:{port}");
    assert_eq!(
        run(&s, &format!("doc('{base}/a.xml')//b/string()")).unwrap(),
        "one two"
    );
    assert_eq!(
        run(&s, &format!("doc('{base}/a.xml') is doc('{base}/a.xml')")).unwrap(),
        "true"
    );
    assert_eq!(
        run(&s, &format!("doc-available('{base}/a.xml')")).unwrap(),
        "true"
    );
    assert_eq!(
        run(&s, &format!("unparsed-text-lines('{base}/notes.txt')")).unwrap(),
        "first second"
    );
    assert_eq!(
        run(&s, &format!("json-doc('{base}/data.json')?name")).unwrap(),
        "Urðr"
    );
    // A URI the query computes, and a redirect on the same host.
    assert_eq!(
        run(&s, &format!("count(doc(concat('{base}', '/in'))//b)")).unwrap(),
        "2"
    );
    assert_eq!(
        code(run(&s, &format!("doc('{base}/missing')"))),
        "err:FODC0002"
    );
}

#[test]
fn needs_the_network_grant() {
    let port = serve();
    let (_dir, engine) = open(
        vec![format!("http://127.0.0.1:{port}")],
        QueryLimits::default(),
    );
    let s = engine.session("plain");
    let base = format!("http://127.0.0.1:{port}");
    assert_eq!(
        code(run(&s, &format!("doc('{base}/a.xml')"))),
        "err:FODC0002"
    );
    assert_eq!(
        run(&s, &format!("doc-available('{base}/a.xml')")).unwrap(),
        "false"
    );
    assert_eq!(
        code(run(&s, &format!("unparsed-text('{base}/notes.txt')"))),
        "err:FOUT1170"
    );
}

#[test]
fn reaches_no_host_the_server_does_not_open() {
    let port = serve();
    let base = format!("http://127.0.0.1:{port}");
    // A redirect to a host that is not open is refused.
    let (_dir, engine) = open(
        vec![format!("http://127.0.0.1:{port}")],
        QueryLimits::default(),
    );
    let s = engine.session("net");
    assert_eq!(code(run(&s, &format!("doc('{base}/out')"))), "err:FODC0002");
    assert_eq!(
        code(run(
            &s,
            &format!("doc('http://127.0.0.1:{}/a.xml')", port ^ 1)
        )),
        "err:FODC0002"
    );
    // Opened without http://, the host is fetched over https: only.
    let (_dir, engine) = open(vec![format!("127.0.0.1:{port}")], QueryLimits::default());
    let s = engine.session("net");
    assert_eq!(
        code(run(&s, &format!("doc('{base}/a.xml')"))),
        "err:FODC0002"
    );
    // Nothing is open without a host list.
    let (_dir, engine) = open(Vec::new(), QueryLimits::default());
    let s = engine.session("net");
    assert_eq!(
        code(run(&s, &format!("doc('{base}/a.xml')"))),
        "err:FODC0002"
    );
}

#[test]
fn documents_over_the_memory_limit_are_refused() {
    let port = serve();
    let (_dir, engine) = open(
        vec![format!("http://127.0.0.1:{port}")],
        QueryLimits {
            memory: Some(64 << 10),
            ..QueryLimits::default()
        },
    );
    let s = engine.session("net");
    let base = format!("http://127.0.0.1:{port}");
    assert_eq!(
        code(run(&s, &format!("unparsed-text('{base}/big.txt')"))),
        "err:FOUT1170"
    );
    assert_eq!(
        run(
            &s,
            &format!("string-length(unparsed-text('{base}/notes.txt'))")
        )
        .unwrap(),
        "13"
    );
}
