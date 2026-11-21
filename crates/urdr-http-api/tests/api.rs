//! The `/v1` routes against a real engine, without TLS (P1-23).
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use tower::ServiceExt;
use urdr_engine::{AccessControl, Engine, ScramCredential};
use urdr_http_api::Api;
use urdr_http_api::auth::{FREE_FAILURES, Peer};
use urdr_http_api::log::{Record, RequestLog};

const PASSWORD: &str = "a long enough password";

struct Setup {
    _dir: tempfile::TempDir,
    engine: Engine,
    router: Router,
    log: Arc<Records>,
}

/// A request log that keeps what it is given.
#[derive(Default)]
struct Records(Mutex<Vec<Record>>);

impl RequestLog for Records {
    fn record(&self, record: Record) {
        self.0.lock().unwrap().push(record);
    }
}

impl Records {
    fn take(&self) -> Vec<Record> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let access = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let engine = Engine::open(dir.path(), Arc::clone(&access)).unwrap();
    engine
        .session("admin")
        .create_user("reader", PASSWORD)
        .unwrap();
    let log = Arc::new(Records::default());
    let api = Api::new(
        engine.clone(),
        access,
        b"fake key".to_vec(),
        1 << 20,
        Some(log.clone()),
    );
    Setup {
        _dir: dir,
        engine,
        router: api.router(),
        log,
    }
}

fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{user}:{password}")))
}

struct Answer {
    status: StatusCode,
    content_type: String,
    retry_after: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn text(&self) -> String {
        String::from_utf8(self.body.clone()).unwrap()
    }
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

async fn call(
    s: &Setup,
    method: &str,
    uri: &str,
    auth: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Answer {
    call_from(s, None, method, uri, auth, headers, body).await
}

/// Like [`call`], from the client address `peer`.
async fn call_from(
    s: &Setup,
    peer: Option<&str>,
    method: &str,
    uri: &str,
    auth: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Answer {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(ip) = peer {
        request = request.extension(Peer(ip.parse().unwrap()));
    }
    if !auth.is_empty() {
        request = request.header(header::AUTHORIZATION, auth);
    }
    for (k, v) in headers {
        request = request.header(*k, *v);
    }
    let response = s
        .router
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_owned());
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Answer {
        status,
        content_type,
        retry_after,
        body,
    }
}

fn admin() -> String {
    basic("admin", PASSWORD)
}

#[tokio::test]
async fn logging_in() {
    let s = setup();
    let none = call(&s, "GET", "/v1/databases", "", &[], vec![]).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    assert_eq!(none.json()["code"], "urdr:AUTH0001");
    for auth in [
        basic("admin", "wrong"),
        basic("nobody", PASSWORD),
        "Basic !!!".into(),
        "Digest x".into(),
        "Bearer nonsense".into(),
    ] {
        let a = call(&s, "GET", "/v1/databases", &auth, &[], vec![]).await;
        assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{auth}");
    }
    assert_eq!(
        call(&s, "GET", "/v1/databases", &admin(), &[], vec![])
            .await
            .status,
        StatusCode::OK
    );

    // A token stands in for the password until it is ended.
    let t = call(&s, "POST", "/v1/tokens", &admin(), &[], vec![]).await;
    assert_eq!(t.status, StatusCode::CREATED);
    assert_eq!(t.json()["expires_in"], 3600);
    let bearer = format!("Bearer {}", t.json()["token"].as_str().unwrap());
    let a = call(&s, "GET", "/v1/databases", &bearer, &[], vec![]).await;
    assert_eq!(a.status, StatusCode::OK);
    // No new token from a token.
    let again = call(&s, "POST", "/v1/tokens", &bearer, &[], vec![]).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    let end = call(&s, "DELETE", "/v1/tokens/current", &bearer, &[], vec![]).await;
    assert_eq!(end.status, StatusCode::NO_CONTENT);
    let a = call(&s, "GET", "/v1/databases", &bearer, &[], vec![]).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tokens_end_with_the_password() {
    let s = setup();
    let reader = basic("reader", PASSWORD);
    let t = call(&s, "POST", "/v1/tokens", &reader, &[], vec![]).await;
    let bearer = format!("Bearer {}", t.json()["token"].as_str().unwrap());
    let ok = call(&s, "GET", "/v1/databases", &bearer, &[], vec![]).await;
    assert_eq!(ok.status, StatusCode::OK);
    s.engine
        .session("admin")
        .set_password("reader", "another long password")
        .unwrap();
    let a = call(&s, "GET", "/v1/databases", &bearer, &[], vec![]).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED);

    // Nor does a token survive its user being dropped and made again.
    let t = call(
        &s,
        "POST",
        "/v1/tokens",
        &basic("reader", "another long password"),
        &[],
        vec![],
    )
    .await;
    let bearer = format!("Bearer {}", t.json()["token"].as_str().unwrap());
    let a = s.engine.session("admin");
    a.drop_user("reader").unwrap();
    a.create_user("reader", "another long password").unwrap();
    let r = call(&s, "GET", "/v1/databases", &bearer, &[], vec![]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn failed_logins_back_off() {
    let s = setup();
    let get = |peer: &'static str, auth: String| {
        let s = &s;
        async move { call_from(s, Some(peer), "GET", "/v1/databases", &auth, &[], vec![]).await }
    };
    for _ in 0..FREE_FAILURES {
        let a = get("192.0.2.1", basic("admin", "wrong")).await;
        assert_eq!(a.status, StatusCode::UNAUTHORIZED);
    }
    // Now even the right password waits, from that address only.
    let a = get("192.0.2.1", admin()).await;
    assert_eq!(a.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(a.json()["code"], "urdr:HTTP0006");
    assert_eq!(a.retry_after.as_deref(), Some("1"));
    assert_eq!(get("192.0.2.2", admin()).await.status, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(get("192.0.2.1", admin()).await.status, StatusCode::OK);
}

#[tokio::test]
async fn cross_site_requests_are_refused() {
    let s = setup();
    let query = serde_json::json!({"query": "1"}).to_string().into_bytes();
    // A form or `text/plain` post needs no CORS preflight: refused.
    for ty in ["text/plain", "application/x-www-form-urlencoded", ""] {
        let headers: &[(&str, &str)] = if ty.is_empty() {
            &[]
        } else {
            &[("content-type", ty)]
        };
        let a = call(&s, "POST", "/v1/query", &admin(), headers, query.clone()).await;
        assert_eq!(a.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{ty}");
        assert_eq!(a.json()["code"], "urdr:HTTP0004");
    }
    let json = [("content-type", "application/json; charset=utf-8")];
    let a = call(&s, "POST", "/v1/query", &admin(), &json, query.clone()).await;
    assert_eq!(a.status, StatusCode::OK);
    // Browsers mark requests other sites make.
    for site in ["cross-site", "Cross-Site"] {
        let a = call(
            &s,
            "GET",
            "/v1/databases",
            &admin(),
            &[("sec-fetch-site", site)],
            vec![],
        )
        .await;
        assert_eq!(a.status, StatusCode::FORBIDDEN);
        assert_eq!(a.json()["code"], "urdr:HTTP0005");
    }
    for site in ["same-origin", "none"] {
        let a = call(
            &s,
            "GET",
            "/v1/databases",
            &admin(),
            &[("sec-fetch-site", site)],
            vec![],
        )
        .await;
        assert_eq!(a.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn bodies_are_limited() {
    let s = setup();
    let a = call(
        &s,
        "PUT",
        "/v1/databases/dict/documents/big.bin",
        &admin(),
        &[],
        vec![0; (1 << 20) + 1],
    )
    .await;
    assert_eq!(a.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(a.json()["code"], "urdr:HTTP0009");
}

#[tokio::test]
async fn resources() {
    let s = setup();
    let a = admin();
    let put = |uri: &'static str| call(&s, "PUT", uri, &a, &[], vec![]);
    assert_eq!(put("/v1/databases/dict").await.status, StatusCode::CREATED);
    assert_eq!(put("/v1/databases/dict").await.status, StatusCode::CONFLICT);
    assert_eq!(
        put("/v1/databases/dict/collections/haller").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        put("/v1/databases/dict/collections/haller/1750")
            .await
            .status,
        StatusCode::CREATED
    );

    // XML by its content type, anything else as binary.
    let xml = [(header::CONTENT_TYPE.as_str(), "application/xml")];
    let stored = call(
        &s,
        "PUT",
        "/v1/databases/dict/documents/haller/1.xml?mode=create",
        &a,
        &xml,
        b"<entry num=\"1\"><lemma>v\xc5\xa1em\xc3\xadr</lemma></entry>".to_vec(),
    )
    .await;
    assert_eq!(stored.status, StatusCode::NO_CONTENT);
    let bad = call(
        &s,
        "PUT",
        "/v1/databases/dict/documents/haller/bad.xml",
        &a,
        &xml,
        b"<entry>".to_vec(),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.json()["code"], "urdr:DOC0001");
    let png = vec![0x89, b'P', b'N', b'G', 0, 255];
    let stored = call(
        &s,
        "PUT",
        "/v1/databases/dict/documents/haller/scan.png",
        &a,
        &[("content-type", "image/png")],
        png.clone(),
    )
    .await;
    assert_eq!(stored.status, StatusCode::NO_CONTENT);
    let mode = call(
        &s,
        "PUT",
        "/v1/databases/dict/documents/haller/1.xml?mode=sometimes",
        &a,
        &xml,
        b"<x/>".to_vec(),
    )
    .await;
    assert_eq!(mode.status, StatusCode::BAD_REQUEST);

    let get = |uri: &'static str| call(&s, "GET", uri, &a, &[], vec![]);
    let doc = get("/v1/databases/dict/documents/haller/1.xml").await;
    assert_eq!(doc.status, StatusCode::OK);
    assert!(doc.content_type.starts_with("application/xml"));
    assert_eq!(doc.text(), "<entry num=\"1\"><lemma>všemír</lemma></entry>");
    let bin = get("/v1/databases/dict/documents/haller/scan.png").await;
    assert_eq!(bin.content_type, "application/octet-stream");
    assert_eq!(bin.body, png);
    let missing = get("/v1/databases/dict/documents/haller/2.xml").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["code"], "urdr:RES0001");

    // Listings, in JSON and XML.
    assert_eq!(
        get("/v1/databases").await.json(),
        serde_json::json!(["dict"])
    );
    assert_eq!(
        get("/v1/databases/dict/collections").await.json(),
        serde_json::json!(["haller", "haller/1750"])
    );
    let list = get("/v1/databases/dict/collections/haller").await.json();
    assert_eq!(list["collections"], serde_json::json!(["haller/1750"]));
    assert_eq!(list["resources"][0]["name"], "1.xml");
    assert_eq!(list["resources"][0]["kind"], "xml");
    assert_eq!(list["resources"][1]["kind"], "binary");
    assert_eq!(list["resources"][1]["size"], 6);
    let as_xml = call(
        &s,
        "GET",
        "/v1/databases",
        &a,
        &[("accept", "application/xml")],
        vec![],
    )
    .await;
    assert!(as_xml.content_type.starts_with("application/xml"));
    assert_eq!(
        as_xml.text(),
        "<databases><database name=\"dict\"/></databases>"
    );
    let html = call(
        &s,
        "GET",
        "/v1/databases",
        &a,
        &[("accept", "text/html")],
        vec![],
    )
    .await;
    assert_eq!(html.status, StatusCode::NOT_ACCEPTABLE);

    // Deleting.
    let del = |uri: &'static str| call(&s, "DELETE", uri, &a, &[], vec![]);
    assert_eq!(
        del("/v1/databases/dict/documents/haller/scan.png")
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        del("/v1/databases/dict/collections/haller/1750")
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        get("/v1/databases/dict/collections").await.json(),
        serde_json::json!(["haller"])
    );
    assert_eq!(
        del("/v1/databases/dict").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(get("/v1/databases").await.json(), serde_json::json!([]));
    assert_eq!(get("/v1/nothing").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn permissions() {
    let s = setup();
    call(&s, "PUT", "/v1/databases/dict", &admin(), &[], vec![]).await;
    let reader = basic("reader", PASSWORD);
    let a = call(&s, "GET", "/v1/databases", &reader, &[], vec![]).await;
    assert_eq!(a.json(), serde_json::json!([]));
    let a = call(&s, "DELETE", "/v1/databases/dict", &reader, &[], vec![]).await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);
    assert_eq!(a.json()["code"], "urdr:PERM0001");
}

async fn query(s: &Setup, accept: &str, body: serde_json::Value) -> Answer {
    call(
        s,
        "POST",
        "/v1/query",
        &admin(),
        &[("accept", accept), ("content-type", "application/json")],
        body.to_string().into_bytes(),
    )
    .await
}

#[tokio::test]
async fn queries() {
    let s = setup();
    let a = admin();
    call(&s, "PUT", "/v1/databases/dict", &a, &[], vec![]).await;
    call(
        &s,
        "PUT",
        "/v1/databases/dict/collections/h",
        &a,
        &[],
        vec![],
    )
    .await;
    call(
        &s,
        "PUT",
        "/v1/databases/dict/documents/h/1.xml",
        &a,
        &[("content-type", "text/xml")],
        b"<d><entry num=\"1\"><lemma>a &amp; b</lemma></entry><entry num=\"2\"/></d>".to_vec(),
    )
    .await;
    let context = serde_json::json!({"database": "dict", "path": "h/1.xml"});

    let r = query(
        &s,
        "application/json",
        serde_json::json!({
            "query": "declare variable $n external; //entry[@num = $n]/@num",
            "context": context,
            "variables": {"n": "2"},
        }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.json(), serde_json::json!(["2"]));

    let r = query(
        &s,
        "application/json",
        serde_json::json!({"query": "(1, 'x', 1 = 1)"}),
    )
    .await;
    assert_eq!(r.json(), serde_json::json!([1, "x", true]));

    // Elements as plain JSON (decision `xml-to-json`), with `arrays` and
    // the W3C form on request.
    let r = query(
        &s,
        "application/json",
        serde_json::json!({"query": "//entry[1]", "context": context}),
    )
    .await;
    assert_eq!(
        r.json(),
        serde_json::json!([{"entry": {"@num": "1", "lemma": "a & b"}}])
    );
    let with = |path: &'static str| {
        call(
            &s,
            "POST",
            path,
            &a,
            &[("content-type", "application/json")],
            serde_json::json!({"query": "//entry[1]", "context": context})
                .to_string()
                .into_bytes(),
        )
    };
    let r = with("/v1/query?arrays=lemma,x").await;
    assert_eq!(
        r.json(),
        serde_json::json!([{"entry": {"@num": "1", "lemma": ["a & b"]}}])
    );
    let r = with("/v1/query?json=w3c").await;
    assert_eq!(
        r.json(),
        serde_json::json!(["<entry num=\"1\"><lemma>a &amp; b</lemma></entry>"])
    );
    let r = with("/v1/query?json=xml").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text());

    // XML: one well-formed document, whatever the items.
    let r = query(
        &s,
        "application/xml",
        serde_json::json!({
            "query": "(//lemma, //entry[1]/@num, 'x < y', 3)",
            "context": context,
        }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(
        r.text(),
        "<r:results xmlns:r=\"urn:urdr:results\">\
         <r:item kind=\"element\"><lemma>a &amp; b</lemma></r:item>\
         <r:item kind=\"attribute\">1</r:item>\
         <r:item kind=\"atomic\" type=\"xs:string\">x &lt; y</r:item>\
         <r:item kind=\"atomic\" type=\"xs:integer\">3</r:item>\
         </r:results>"
    );

    // Errors carry their code.
    let r = query(&s, "application/json", serde_json::json!({"query": "1 +"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["code"], "err:XPST0003");
    let r = query(&s, "application/json", serde_json::json!({"query": 1})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["code"], "urdr:HTTP0001");
}

#[tokio::test]
async fn queries_may_set_their_timezone() {
    let s = setup();
    let tz = |body| query(&s, "application/json", body);
    let q = "string(implicit-timezone())";
    let r = tz(serde_json::json!({"query": q})).await;
    assert_eq!(r.json(), serde_json::json!(["PT0S"]));
    let r = tz(serde_json::json!({"query": q, "timezone": "+01:00"})).await;
    assert_eq!(r.json(), serde_json::json!(["PT1H"]));
    let r = tz(serde_json::json!({"query": q, "timezone": "Europe/Prague"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["code"], "urdr:HTTP0001");
}

#[tokio::test]
async fn requests_are_logged() {
    let s = setup();
    let peer = Some("192.0.2.7");
    let xml = [("content-type", "application/xml")];
    let put = "/v1/databases/lib/documents/books/a%20b.xml";
    call_from(&s, peer, "PUT", "/v1/databases/lib", &admin(), &[], vec![]).await;
    let books = "/v1/databases/lib/collections/books";
    call_from(&s, peer, "PUT", books, &admin(), &[], vec![]).await;
    call_from(&s, peer, "PUT", put, &admin(), &xml, b"<secret/>".to_vec()).await;
    let body = serde_json::json!({
        "query": "declare variable $n external; string-length($n)",
        "variables": {"n": "a variable value"},
        "context": {"database": "lib", "path": "books/a b.xml"},
    });
    let json = [("content-type", "application/json")];
    let body = body.to_string().into_bytes();
    call_from(&s, peer, "POST", "/v1/query", &admin(), &json, body).await;
    call_from(
        &s,
        peer,
        "GET",
        "/v1/databases",
        &basic("reader", "wrong password"),
        &[],
        vec![],
    )
    .await;
    call(&s, "GET", "/v1/nothing", &admin(), &[], vec![]).await;
    let log = s.log.take();
    let seen: Vec<_> = log
        .iter()
        .map(|r| (r.method.as_str(), r.route.as_str(), r.status))
        .collect();
    assert_eq!(
        seen,
        [
            ("PUT", "/v1/databases/{database}", Some(201)),
            (
                "PUT",
                "/v1/databases/{database}/collections/{path}",
                Some(201)
            ),
            (
                "PUT",
                "/v1/databases/{database}/documents/{path}",
                Some(204)
            ),
            ("POST", "/v1/query", Some(200)),
            ("GET", "/v1/databases", Some(401)),
        ],
        "a request for no route is not logged"
    );
    let store = &log[2];
    assert_eq!(
        (store.database.as_str(), store.path.as_str()),
        ("lib", "books/a b.xml")
    );
    assert_eq!(store.user, "admin");
    assert_eq!(store.address, "192.0.2.7".parse().ok());
    let q = &log[3];
    assert_eq!(q.query, "declare variable $n external; string-length($n)");
    assert_eq!(
        (q.database.as_str(), q.path.as_str()),
        ("lib", "books/a b.xml")
    );
    assert_eq!(q.items, 1);
    let refused = &log[4];
    assert_eq!(refused.user, "reader", "the name a failed login gave");
    let (code, _) = refused.error.as_ref().unwrap();
    assert_eq!(code, "urdr:AUTH0001");
    // Never a body, a credential or a variable's value.
    let all = format!("{log:?}");
    for secret in ["secret", "wrong password", "a variable value", PASSWORD] {
        assert!(!all.contains(secret), "the log holds {secret:?}");
    }
}

#[tokio::test]
async fn a_request_cut_off_is_logged() {
    let s = setup();
    call(&s, "PUT", "/v1/databases/lib", &admin(), &[], vec![]).await;
    s.log.take();
    // A body that never arrives; the client gives up first.
    let (_sender, body) = http_body_util::Channel::<axum::body::Bytes>::new(1);
    let request = Request::builder()
        .method("PUT")
        .uri("/v1/databases/lib/documents/a.xml")
        .header(header::AUTHORIZATION, admin())
        .body(Body::new(body))
        .unwrap();
    let answer = s.router.clone().oneshot(request);
    let waited = tokio::time::timeout(std::time::Duration::from_millis(200), answer).await;
    assert!(waited.is_err(), "the request should still be waiting");
    let log = s.log.take();
    assert_eq!(log.len(), 1);
    assert_eq!((log[0].status, log[0].user.as_str()), (None, "admin"));
}
