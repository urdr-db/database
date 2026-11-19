//! The `/v1` routes against a real engine, without TLS (P1-23).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use tower::ServiceExt;
use urdr_engine::{AccessControl, Engine, ScramCredential};
use urdr_http_api::Api;

const PASSWORD: &str = "a long enough password";

struct Setup {
    _dir: tempfile::TempDir,
    router: Router,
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
    let api = Api::new(engine, access, b"fake key".to_vec(), 1 << 20);
    Setup {
        _dir: dir,
        router: api.router(),
    }
}

fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{user}:{password}")))
}

struct Answer {
    status: StatusCode,
    content_type: String,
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
    let mut request = Request::builder().method(method).uri(uri);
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
