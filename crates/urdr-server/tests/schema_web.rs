//! Schemas fetched from the web (package SA-08, decision
//! `schema-sources`), against a local HTTPS server: downloaded once from a
//! listed site and kept, refused for unlisted sites, internal addresses,
//! plain `http:`, and downloads that are too large or too slow.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use urdr_engine::{
    AccessControl, CancelToken, Engine, ErrorCode, Grant, Privilege, QueryRequest, SchemaSites,
    SchemaSitesConfig, ScramCredential, Session, StoreMode, ValidationStatus,
};
use urdr_server::schema_tls::RustlsSchemaTls;

const PASSWORD: &str = "a long enough password";

const MAIN_XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:include schemaLocation="types.xsd"/>
  <xs:element name="letter">
    <xs:complexType><xs:attribute name="n" type="number" use="required"/></xs:complexType>
  </xs:element>
</xs:schema>"#;

const TYPES_XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="number"><xs:restriction base="xs:integer"/></xs:simpleType>
</xs:schema>"#;

/// A RELAX NG grammar that includes another and embeds a Schematron rule.
const MAIN_RNG: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0"
    xmlns:sch="http://purl.oclc.org/dsdl/schematron">
  <include href="part.rng"/>
  <start><element name="letter"><ref name="n"/>
    <sch:pattern><sch:rule context="letter">
      <sch:assert test="@n != '0'">n is not 0</sch:assert>
    </sch:rule></sch:pattern>
  </element></start>
</grammar>"#;

const PART_RNG: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0">
  <define name="n"><attribute name="n"/></define>
</grammar>"#;

/// A DTD with an external parameter entity of its own.
const LETTER_DTD: &str =
    "<!ENTITY % parts SYSTEM \"parts.ent\">%parts;\n<!ATTLIST letter n CDATA #REQUIRED>";
const PARTS_ENT: &str = "<!ELEMENT letter EMPTY>";

/// A local HTTPS server for `localhost` that counts the requests for each
/// path.
struct Site {
    port: u16,
    cert_pem: String,
    hits: Arc<Mutex<BTreeMap<String, usize>>>,
}

impl Site {
    fn start() -> Self {
        let key = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let cert_pem = key.cert.pem();
        let certs = vec![CertificateDer::from_pem_slice(cert_pem.as_bytes()).unwrap()];
        let private =
            PrivateKeyDer::from_pem_slice(key.signing_key.serialize_pem().as_bytes()).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs, private)
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(BTreeMap::new()));
        let counted = Arc::clone(&hits);
        std::thread::spawn(move || {
            for tcp in listener.incoming() {
                let Ok(tcp) = tcp else { continue };
                let config = Arc::clone(&config);
                let hits = Arc::clone(&counted);
                std::thread::spawn(move || {
                    let conn = rustls::ServerConnection::new(config).unwrap();
                    let mut stream = rustls::StreamOwned::new(conn, tcp);
                    let mut reader = BufReader::new(&mut stream);
                    let mut first = String::new();
                    if reader.read_line(&mut first).is_err() {
                        return;
                    }
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                            break;
                        }
                    }
                    let path = first.split(' ').nth(1).unwrap_or("").to_owned();
                    *hits.lock().unwrap().entry(path.clone()).or_default() += 1;
                    let reply = answer(&path, port);
                    let _ = stream.write_all(&reply);
                    stream.conn.send_close_notify();
                    let _ = stream.flush();
                });
            }
        });
        Site {
            port,
            cert_pem,
            hits,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("https://localhost:{}{path}", self.port)
    }

    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

fn ok(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn answer(path: &str, port: u16) -> Vec<u8> {
    match path {
        "/s/main.xsd" => ok(MAIN_XSD),
        "/s/types.xsd" => ok(TYPES_XSD),
        "/s/main.rng" => ok(MAIN_RNG),
        "/s/part.rng" => ok(PART_RNG),
        "/s/letter.dtd" => ok(LETTER_DTD),
        "/s/parts.ent" => ok(PARTS_ENT),
        "/chunked.xsd" => {
            let (a, b) = TYPES_XSD.split_at(40);
            format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n",
                a.len(),
                b.len()
            )
            .into_bytes()
        }
        "/moved.xsd" => format!(
            "HTTP/1.1 301 Moved\r\nLocation: https://localhost:{port}/s/main.xsd\r\nContent-Length: 0\r\n\r\n"
        )
        .into_bytes(),
        "/away.xsd" => {
            b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.test/a.xsd\r\nContent-Length: 0\r\n\r\n"
                .to_vec()
        }
        "/loop.xsd" => b"HTTP/1.1 302 Found\r\nLocation: /loop.xsd\r\nContent-Length: 0\r\n\r\n".to_vec(),
        "/big.xsd" => b"HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\n".to_vec(),
        "/endless.xsd" => {
            let mut r = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
            r.extend(std::iter::repeat_n(b' ', 4096));
            r
        }
        "/slow.xsd" => {
            std::thread::sleep(Duration::from_secs(3));
            ok(TYPES_XSD)
        }
        "/gone.xsd" => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
    }
}

fn sites(hosts: &[&str], tweak: impl FnOnce(&mut SchemaSitesConfig)) -> SchemaSites {
    let mut config = SchemaSitesConfig {
        hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
        ..SchemaSitesConfig::default()
    };
    tweak(&mut config);
    SchemaSites::new(&config).unwrap()
}

/// An engine in `root` with database `db`, collection `c`, and user
/// `reader` who may read it, listing `localhost` as a schema site.
fn engine(root: &Path, site: &Site, schema_sites: SchemaSites) -> Engine {
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    access
        .create_user("reader", &ScramCredential::new(PASSWORD, 4096).unwrap())
        .unwrap();
    access
        .grant_user(
            "reader",
            Grant::Database {
                database: "db".into(),
                privilege: Privilege::Read,
            },
        )
        .unwrap();
    let tls = RustlsSchemaTls::new(Some(site.cert_pem.as_bytes())).unwrap();
    let engine = Engine::open(root, Arc::new(access))
        .unwrap()
        .with_schema_sites(schema_sites, Arc::new(tls));
    let admin = engine.session("admin");
    if admin.create_database("db").is_ok() {
        admin.create_collection("db", "c").unwrap();
    }
    engine
}

fn local(hosts: &[&str]) -> SchemaSites {
    sites(hosts, |_| {}).allowing_internal_addresses()
}

fn letter(url: &str, n: &str) -> Vec<u8> {
    format!(
        r#"<letter xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="{url}" n="{n}"/>"#
    )
    .into_bytes()
}

#[test]
fn listed_schema_is_fetched_once_and_kept() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let url = site.url("/s/main.xsd");
    {
        let engine = engine(dir.path(), &site, local(&["localhost"]));
        let reader = engine.session("reader");
        let report = reader
            .validate("db", "c/1.xml", &letter(&url, "12"), "")
            .unwrap();
        assert_eq!(report.status, ValidationStatus::Valid, "{report:?}");
        assert_eq!(report.schemas, [url.clone(), site.url("/s/types.xsd")]);
        let report = reader
            .validate("db", "c/1.xml", &letter(&url, "twelve"), "")
            .unwrap();
        assert_eq!(report.status, ValidationStatus::Invalid);
        assert_eq!(
            (site.hits("/s/main.xsd"), site.hits("/s/types.xsd")),
            (1, 1)
        );

        let copies = reader.schema_copies().unwrap();
        let urls: Vec<&str> = copies.iter().map(|c| c.url.as_str()).collect();
        assert_eq!(urls, [url.as_str(), site.url("/s/types.xsd").as_str()]);
        assert_eq!(copies[0].bytes, MAIN_XSD.len() as u64);
    }
    // A new engine on the same folder uses the kept copies.
    let engine = engine(dir.path(), &site, local(&["localhost"]));
    let reader = engine.session("reader");
    let report = reader
        .validate("db", "c/1.xml", &letter(&url, "1"), "")
        .unwrap();
    assert_eq!(report.status, ValidationStatus::Valid);
    assert_eq!(site.hits("/s/main.xsd"), 1);
    // The host's case and a fragment do not make another copy.
    let other = url.replace("localhost", "LOCALHOST") + "#top";
    reader
        .validate("db", "c/1.xml", &letter(&other, "1"), "")
        .unwrap();
    assert_eq!(site.hits("/s/main.xsd"), 1);

    // Only an administrator refreshes, and the refresh downloads again.
    let e = reader.refresh_schemas(&[]).unwrap_err();
    assert_eq!(e.code, ErrorCode::PERM0001);
    let e = reader.forget_schema(&url).unwrap_err();
    assert_eq!(e.code, ErrorCode::PERM0001);
    let admin = engine.session("admin");
    let refreshed = admin.refresh_schemas(std::slice::from_ref(&url)).unwrap();
    assert_eq!(refreshed.len(), 1);
    assert_eq!(site.hits("/s/main.xsd"), 2);
    admin.refresh_schemas(&[]).unwrap();
    assert_eq!(
        (site.hits("/s/main.xsd"), site.hits("/s/types.xsd")),
        (3, 2)
    );
    admin.forget_schema(&url).unwrap();
    assert_eq!(admin.schema_copies().unwrap().len(), 1);
    assert_eq!(
        admin.forget_schema(&url).unwrap_err().code,
        ErrorCode::RES0001
    );
}

#[test]
fn relax_ng_and_dtd_come_from_listed_sites_too() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), &site, local(&["localhost"]));
    let reader = engine.session("reader");
    let rng = site.url("/s/main.rng");
    let model = |n: &str| {
        format!(r#"<?xml-model href="{rng}" schematypens="http://relaxng.org/ns/structure/1.0"?><letter n="{n}"/>"#)
            .into_bytes()
    };
    let ok = reader.validate("db", "c/1.xml", &model("1"), "").unwrap();
    assert_eq!(ok.status, ValidationStatus::Valid, "{ok:?}");
    assert_eq!(ok.schemas, [rng.clone(), site.url("/s/part.rng")]);
    // The embedded rule runs on the downloaded grammar.
    let zero = reader.validate("db", "c/1.xml", &model("0"), "").unwrap();
    assert_eq!(zero.status, ValidationStatus::Invalid, "{zero:?}");
    assert_eq!(zero.issues[0].message, "n is not 0");
    assert_eq!((site.hits("/s/main.rng"), site.hits("/s/part.rng")), (1, 1));

    let dtd = site.url("/s/letter.dtd");
    let doctype =
        |attrs: &str| format!(r#"<!DOCTYPE letter SYSTEM "{dtd}"><letter{attrs}/>"#).into_bytes();
    let ok = reader
        .validate("db", "c/1.xml", &doctype(r#" n="1""#), "")
        .unwrap();
    assert_eq!(ok.status, ValidationStatus::Valid, "{ok:?}");
    assert_eq!(ok.schemas, [dtd.clone(), site.url("/s/parts.ent")]);
    let bad = reader.validate("db", "c/1.xml", &doctype(""), "").unwrap();
    assert_eq!(bad.status, ValidationStatus::Invalid, "{bad:?}");
    assert_eq!(
        (site.hits("/s/letter.dtd"), site.hits("/s/parts.ent")),
        (1, 1)
    );

    // An unlisted site is refused for these languages as for XSD.
    let unlisted = r#"<!DOCTYPE letter SYSTEM "https://example.org/l.dtd"><letter/>"#;
    let e = reader
        .validate("db", "c/1.xml", unlisted.as_bytes(), "")
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::PERM0001, "{e:?}");
}

#[test]
fn chunked_answers_and_redirects() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), &site, local(&["localhost"]));
    let reader = engine.session("reader");
    let report = reader
        .validate("db", "c/1.xml", &letter(&site.url("/moved.xsd"), "3"), "")
        .unwrap();
    assert_eq!(report.status, ValidationStatus::Valid, "{report:?}");
    assert_eq!(site.hits("/s/main.xsd"), 1);
    let copies = reader.schema_copies().unwrap();
    let moved = copies
        .iter()
        .find(|c| c.url.ends_with("/moved.xsd"))
        .unwrap();
    assert_eq!(moved.source, site.url("/s/main.xsd"));

    let schema = format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:include schemaLocation="{}"/>
             <xs:element name="n" type="number"/>
           </xs:schema>"#,
        site.url("/chunked.xsd")
    );
    let admin = engine.session("admin");
    admin
        .store_document(
            "db",
            "c/n.xsd",
            urdr_engine::StoreMode::Create,
            schema.into_bytes(),
        )
        .unwrap();
    let report = reader
        .validate("db", "c/2.xml", b"<n>7</n>", "n.xsd")
        .unwrap();
    assert_eq!(report.status, ValidationStatus::Valid, "{report:?}");
}

fn refused(engine: &Engine, url: &str) -> urdr_engine::EngineError {
    engine
        .session("reader")
        .validate("db", "c/1.xml", &letter(url, "1"), "")
        .unwrap_err()
}

#[test]
fn unlisted_sites_and_plain_http_are_refused() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), &site, local(&["schemas.example.org"]));
    let e = refused(&engine, &site.url("/s/main.xsd"));
    assert_eq!(e.code, ErrorCode::PERM0001);
    assert!(e.message.contains("--allow-schema-host"), "{}", e.message);
    let e = refused(
        &engine,
        &format!("http://localhost:{}/s/main.xsd", site.port),
    );
    // Plain http: on an unlisted site is refused as any unlisted site,
    // whether or not the user agreed to plain http.
    assert_eq!(e.code, ErrorCode::PERM0001);
    assert!(e.message.contains("--allow-schema-host"), "{}", e.message);
    let e = refused(&engine, "file:///etc/passwd");
    assert_eq!(e.code, ErrorCode::PERM0001);
    assert_eq!(site.hits("/s/main.xsd"), 0);
}

/// A local plain HTTP server for `localhost`, counting requests.
struct PlainSite {
    port: u16,
    hits: Arc<Mutex<BTreeMap<String, usize>>>,
}

impl PlainSite {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(BTreeMap::new()));
        let counted = Arc::clone(&hits);
        std::thread::spawn(move || {
            for tcp in listener.incoming() {
                let Ok(mut tcp) = tcp else { continue };
                let hits = Arc::clone(&counted);
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(tcp.try_clone().unwrap());
                    let mut first = String::new();
                    if reader.read_line(&mut first).is_err() {
                        return;
                    }
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                            break;
                        }
                    }
                    let path = first.split(' ').nth(1).unwrap_or("").to_owned();
                    *hits.lock().unwrap().entry(path.clone()).or_default() += 1;
                    let _ = tcp.write_all(&answer(&path, port));
                    let _ = tcp.flush();
                });
            }
        });
        PlainSite { port, hits }
    }

    fn url(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.port)
    }

    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
}

#[test]
fn plain_http_only_after_the_user_agrees_then_for_everyone() {
    let site = Site::start();
    let plain = PlainSite::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), &site, local(&["localhost"]));
    let reader = engine.session("reader");
    let url = plain.url("/s/main.xsd");

    // Not agreed: nothing is downloaded, and the report says what was
    // not, so the client can ask.
    let asked = reader
        .validate("db", "c/1.xml", &letter(&url, "1"), "")
        .unwrap();
    assert_eq!(asked.status, ValidationStatus::NoSchema, "{asked:?}");
    assert_eq!(asked.http_schemas, std::slice::from_ref(&url));
    assert!(asked.note.contains("plain http"), "{}", asked.note);
    assert_eq!(plain.hits("/s/main.xsd"), 0);
    let outline = reader
        .describe_schema("db", "c/1.xml", &letter(&url, "1"), "")
        .unwrap();
    assert!(!outline.found);
    assert_eq!(outline.http_schemas, std::slice::from_ref(&url));

    // Agreed: downloaded once, the include too (over plain http, as the
    // schema names it relative to itself).
    let ok = reader
        .validate_with("db", "c/1.xml", &letter(&url, "1"), "", true)
        .unwrap();
    assert_eq!(ok.status, ValidationStatus::Valid, "{ok:?}");
    assert!(ok.http_schemas.is_empty());
    assert_eq!(
        (plain.hits("/s/main.xsd"), plain.hits("/s/types.xsd")),
        (1, 1)
    );

    // The copy then serves everyone, agreed or not (decision card of 23
    // Nov 2026), and is marked as downloaded over plain http.
    let admin = engine.session("admin");
    let again = admin
        .validate("db", "c/1.xml", &letter(&url, "x"), "")
        .unwrap();
    assert_eq!(again.status, ValidationStatus::Invalid, "{again:?}");
    assert_eq!(plain.hits("/s/main.xsd"), 1);
    let copies = admin.schema_copies().unwrap();
    assert!(copies.iter().all(|c| c.plain_http), "{copies:?}");

    // An administrator's refresh downloads it again the way it came.
    admin.refresh_schemas(std::slice::from_ref(&url)).unwrap();
    assert_eq!(plain.hits("/s/main.xsd"), 2);

    // Agreeing never reaches beyond the listed sites.
    let unlisted = letter("http://example.org/s.xsd", "1");
    let e = reader
        .validate_with("db", "c/1.xml", &unlisted, "", true)
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::PERM0001);
}

#[test]
fn a_redirect_to_an_unlisted_site_is_refused() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), &site, local(&["localhost"]));
    let e = refused(&engine, &site.url("/away.xsd"));
    assert_eq!(e.code, ErrorCode::PERM0001, "{}", e.message);
    assert!(e.message.contains("elsewhere.test"), "{}", e.message);
    let e = refused(&engine, &site.url("/loop.xsd"));
    assert_eq!(e.code, ErrorCode::SCHM0001, "{}", e.message);
    assert!(e.message.contains("redirects"), "{}", e.message);
}

#[test]
fn internal_addresses_are_refused() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    // Listed, but `localhost` is the server itself.
    let engine = engine(
        dir.path(),
        &site,
        sites(&["localhost", "127.0.0.1"], |_| {}),
    );
    let e = refused(&engine, &site.url("/s/main.xsd"));
    assert_eq!(e.code, ErrorCode::PERM0001);
    assert!(
        e.message.contains("inside the server's own network"),
        "{}",
        e.message
    );
    let e = refused(
        &engine,
        &format!("https://127.0.0.1:{}/s/main.xsd", site.port),
    );
    assert_eq!(e.code, ErrorCode::PERM0001);
    assert_eq!(site.hits("/s/main.xsd"), 0);
}

#[test]
fn size_and_time_limits() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let limited = sites(&["localhost"], |c| {
        c.max_file_bytes = 1000;
        c.timeout = Duration::from_secs(1);
    })
    .allowing_internal_addresses();
    let engine = engine(dir.path(), &site, limited);
    for path in ["/big.xsd", "/endless.xsd"] {
        let e = refused(&engine, &site.url(path));
        assert_eq!(e.code, ErrorCode::SCHM0001);
        assert!(
            e.message.contains("larger than the limit"),
            "{path}: {}",
            e.message
        );
    }
    let e = refused(&engine, &site.url("/slow.xsd"));
    assert_eq!(e.code, ErrorCode::SCHM0001);
    assert!(e.message.contains("too long"), "{}", e.message);
    let e = refused(&engine, &site.url("/gone.xsd"));
    assert_eq!(e.code, ErrorCode::SCHM0001);
    assert!(e.message.contains("404"), "{}", e.message);
    // Nothing was kept.
    assert!(engine.session("admin").schema_copies().unwrap().is_empty());
}

#[test]
fn store_limits() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let one = sites(&["localhost"], |c| c.max_files = 1).allowing_internal_addresses();
    let engine = engine(dir.path(), &site, one);
    // The main schema fits; its include would be a second copy.
    let e = refused(&engine, &site.url("/s/main.xsd"));
    assert_eq!(e.code, ErrorCode::SCHM0001);
    assert!(e.message.contains("at most 1"), "{}", e.message);
}

#[test]
fn nothing_is_fetched_without_a_list() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(
        dir.path(),
        &site,
        SchemaSites::none().allowing_internal_addresses(),
    );
    let e = refused(&engine, &site.url("/s/main.xsd"));
    assert_eq!(e.code, ErrorCode::PERM0001);
    assert_eq!(site.hits("/s/main.xsd"), 0);
}

#[test]
fn administrators_edit_the_list_while_the_server_runs() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let url = site.url("/s/main.xsd");
    {
        let engine = engine(dir.path(), &site, local(&["schemas.example.org"]));
        let reader = engine.session("reader");
        let admin = engine.session("admin");
        assert_eq!(refused(&engine, &url).code, ErrorCode::PERM0001);
        let e = reader.add_schema_site("localhost").unwrap_err();
        assert_eq!(e.code, ErrorCode::PERM0001);
        assert_eq!(
            admin.add_schema_site("a*b").unwrap_err().code,
            ErrorCode::RES0003
        );
        let list = admin.add_schema_site("LocalHost").unwrap();
        assert_eq!(list.fixed, ["schemas.example.org"]);
        assert_eq!(list.added, ["localhost"]);
        // At once, for everyone.
        let report = reader
            .validate("db", "c/1.xml", &letter(&url, "1"), "")
            .unwrap();
        assert_eq!(report.status, ValidationStatus::Valid, "{report:?}");
        assert_eq!(reader.schema_sites(), list);
        // Sites from the configuration change only there.
        let e = admin.remove_schema_site("schemas.example.org").unwrap_err();
        assert_eq!(e.code, ErrorCode::PERM0001);
        assert!(e.message.contains("configuration"), "{}", e.message);
        assert_eq!(
            admin.remove_schema_site("nowhere.test").unwrap_err().code,
            ErrorCode::RES0001
        );
    }
    // The server kept the added site.
    let engine = engine(dir.path(), &site, local(&["schemas.example.org"]));
    let admin = engine.session("admin");
    assert_eq!(admin.schema_sites().added, ["localhost"]);
    let reader = engine.session("reader");
    reader
        .validate("db", "c/1.xml", &letter(&url, "1"), "")
        .unwrap();
    assert_eq!(site.hits("/s/main.xsd"), 1);
    // Removed, its kept copies are no longer used.
    let list = admin.remove_schema_site("localhost").unwrap();
    assert!(list.added.is_empty());
    assert_eq!(refused(&engine, &url).code, ErrorCode::PERM0001);
}

#[test]
fn an_added_site_still_never_reaches_internal_addresses() {
    let site = Site::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), &site, sites(&[], |_| {}));
    engine
        .session("admin")
        .add_schema_site("localhost")
        .unwrap();
    let e = refused(&engine, &site.url("/s/main.xsd"));
    assert_eq!(e.code, ErrorCode::PERM0001);
    assert!(
        e.message.contains("inside the server's own network"),
        "{}",
        e.message
    );
}

/// Runs `query`, giving its items or its error code.
fn query(session: &Session, query: &str) -> Result<Vec<String>, String> {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    session
        .execute(&request, &CancelToken::new())
        .map_err(|e| format!("{} {}", e.code, e.message))?
        .map(|i| {
            i.map(|i| String::from_utf8(i.data).unwrap())
                .map_err(|e| format!("{} {}", e.code, e.message))
        })
        .collect()
}

#[test]
fn queries_import_schemas_from_listed_sites() {
    let site = Site::start();
    let plain = PlainSite::start();
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), &site, local(&["localhost"]));
    let admin = engine.session("admin");
    admin
        .store_document(
            "db",
            "c/1.xml",
            StoreMode::Upsert,
            br#"<letter n="12"/>"#.to_vec(),
        )
        .unwrap();
    let reader = engine.session("reader");
    let url = site.url("/s/main.xsd");
    let q = format!(
        "import schema '' at '{url}'; data((validate {{ doc('/db/c/1.xml') }})/letter/@n) + 1"
    );
    assert_eq!(query(&reader, &q).unwrap(), ["13"]);
    assert_eq!(query(&reader, &q).unwrap(), ["13"]);
    // Downloaded once, include too, and compiled once.
    assert_eq!(
        (site.hits("/s/main.xsd"), site.hits("/s/types.xsd")),
        (1, 1)
    );

    // An unlisted site is refused.
    let e = query(
        &reader,
        "import schema '' at 'https://example.org/s.xsd'; 1",
    )
    .unwrap_err();
    assert!(e.starts_with("err:XQST0059"), "{e}");
    assert!(e.contains("example.org"), "{e}");

    // A query never agrees to plain http: until someone agreed while
    // validating, the schema is not downloaded.
    let http = plain.url("/s/main.xsd");
    let q = format!("import schema '' at '{http}'; (validate {{ doc('/db/c/1.xml') }}) ! 1");
    let e = query(&reader, &q).unwrap_err();
    assert!(e.starts_with("err:XQST0059"), "{e}");
    assert!(e.contains("plain http"), "{e}");
    assert_eq!(plain.hits("/s/main.xsd"), 0);
    reader
        .validate_with("db", "c/2.xml", &letter(&http, "1"), "", true)
        .unwrap();
    assert_eq!(query(&reader, &q).unwrap(), ["1"]);
    assert_eq!(plain.hits("/s/main.xsd"), 1);
}
