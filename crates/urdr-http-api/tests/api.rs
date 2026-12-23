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
use urdr_http_api::auth::{FREE_FAILURES, Peer};

const PASSWORD: &str = "a long enough password";

struct Setup {
    _dir: tempfile::TempDir,
    engine: Engine,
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
    let api = Api::new(
        engine.clone(),
        access,
        b"fake key".to_vec(),
        1 << 20,
        Default::default(),
    );
    Setup {
        _dir: dir,
        engine,
        router: api.router(),
    }
}

fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{user}:{password}")))
}

struct Answer {
    status: StatusCode,
    content_type: String,
    retry_after: Option<String>,
    etag: Option<String>,
    documents_changed: Option<String>,
    headers: axum::http::HeaderMap,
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
    let etag = response
        .headers()
        .get(header::ETAG)
        .map(|v| v.to_str().unwrap().to_owned());
    let documents_changed = response
        .headers()
        .get("urdr-documents-changed")
        .map(|v| v.to_str().unwrap().to_owned());
    let headers = response.headers().clone();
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
        etag,
        documents_changed,
        headers,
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
    // Stored XML may hold XHTML scripts; the API shares Studio's origin,
    // so a browser must not run them or guess another type.
    assert_eq!(doc.headers["x-content-type-options"], "nosniff");
    assert_eq!(doc.headers["content-security-policy"], "sandbox");
    let bin = get("/v1/databases/dict/documents/haller/scan.png").await;
    assert_eq!(bin.content_type, "application/octet-stream");
    assert_eq!(bin.body, png);
    let missing = get("/v1/databases/dict/documents/haller/2.xml").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["code"], "urdr:RES0001");
    assert_eq!(missing.headers["content-security-policy"], "sandbox");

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
async fn saves_only_if_unchanged() {
    let s = setup();
    let a = admin();
    let doc = "/v1/databases/dict/documents/c/1.xml";
    call(&s, "PUT", "/v1/databases/dict", &a, &[], vec![]).await;
    call(
        &s,
        "PUT",
        "/v1/databases/dict/collections/c",
        &a,
        &[],
        vec![],
    )
    .await;
    let ct = (header::CONTENT_TYPE.as_str(), "application/xml");
    let put = async |headers: &[(&str, &str)], body: &[u8]| {
        let mut all = vec![ct];
        all.extend_from_slice(headers);
        call(&s, "PUT", doc, &a, &all, body.to_vec()).await
    };

    // If-None-Match: * creates only.
    let created = put(&[("if-none-match", "*")], b"<a>1</a>").await;
    assert_eq!(created.status, StatusCode::NO_CONTENT);
    let first = created.etag.unwrap();
    assert!(first.starts_with('"') && first.ends_with('"'), "{first}");
    let again = put(&[("if-none-match", "*")], b"<a>1</a>").await;
    assert_eq!(again.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(again.json()["code"], "urdr:RES0004");

    // GET gives the same ETag.
    let got = call(&s, "GET", doc, &a, &[], vec![]).await;
    assert_eq!(got.etag.as_deref(), Some(first.as_str()));

    // Someone else saves; the save with the old tag is refused.
    let theirs = put(&[], b"<a>theirs</a>").await.etag.unwrap();
    assert_ne!(theirs, first);
    let stale = put(&[("if-match", &first)], b"<a>mine</a>").await;
    assert_eq!(stale.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(stale.json()["code"], "urdr:RES0004");
    let now = call(&s, "GET", doc, &a, &[], vec![]).await;
    assert_eq!(now.text(), "<a>theirs</a>");

    // With the current tag it goes through.
    let mine = put(&[("if-match", &theirs)], b"<a>mine</a>").await;
    assert_eq!(mine.status, StatusCode::NO_CONTENT);
    let mine = mine.etag.unwrap();

    // The listing shows the version inside the tag.
    let listing = call(
        &s,
        "GET",
        "/v1/databases/dict/collections/c",
        &a,
        &[],
        vec![],
    )
    .await;
    assert_eq!(
        format!(
            "\"{}\"",
            listing.json()["resources"][0]["version"].as_str().unwrap()
        ),
        mine
    );

    // Forms that cannot be honoured are refused, never ignored.
    for bad in [
        ("if-match", "W/\"1\""),
        ("if-match", "\"1\", \"2\""),
        ("if-match", "1"),
        ("if-none-match", "\"1\""),
    ] {
        let r = put(&[bad], b"<a/>").await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad:?}");
    }

    // If-Match: * replaces only.
    let missing = call(
        &s,
        "PUT",
        "/v1/databases/dict/documents/c/2.xml",
        &a,
        &[ct, ("if-match", "*")],
        b"<a/>".to_vec(),
    )
    .await;
    assert_eq!(missing.status, StatusCode::PRECONDITION_FAILED);

    // Deletes check the tag too.
    let stale = call(&s, "DELETE", doc, &a, &[("if-match", &theirs)], vec![]).await;
    assert_eq!(stale.status, StatusCode::PRECONDITION_FAILED);
    let gone = call(&s, "DELETE", doc, &a, &[("if-match", &mine)], vec![]).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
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

    // `cores` asks for fewer threads than the server's number, or for
    // more, which it does not get: a loop long enough to be handed to
    // other threads gives the same.
    let rows = "declare function local:r($s) { for $x in $s return \
                <r n='{$x}'>{ sum(for $i in 1 to 40 return $i * $x) }</r> }; \
                let $r := local:r(1 to 3000) return (count($r), string($r[3000]), \
                every $i in 2 to 3000 satisfies $r[$i - 1] << $r[$i])";
    for cores in [
        serde_json::Value::Null,
        0.into(),
        1.into(),
        2.into(),
        1000.into(),
    ] {
        let mut body = serde_json::json!({ "query": rows });
        if !cores.is_null() {
            body["cores"] = cores.clone();
        }
        let r = query(&s, "application/json", body).await;
        assert_eq!(r.status, StatusCode::OK, "{cores}: {}", r.text());
        assert_eq!(
            r.json(),
            serde_json::json!([3000, "2460000", true]),
            "{cores}"
        );
    }
    let r = query(
        &s,
        "application/json",
        serde_json::json!({ "query": "1", "cores": -1 }),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text());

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
async fn stylesheets_run_over_stored_documents() {
    let s = setup();
    let a = admin();
    let session = s.engine.session("admin");
    session.create_database("dict").unwrap();
    session.create_collection("dict", "e").unwrap();
    session
        .store_document(
            "dict",
            "e/1.xml",
            urdr_engine::StoreMode::Create,
            b"<entry><form>water</form></entry>".to_vec(),
        )
        .unwrap();
    session
        .store_document(
            "dict",
            "e/html.xsl",
            urdr_engine::StoreMode::Create,
            br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 <xsl:param name="title" select="'Entry'"/>
                 <xsl:output method="html" indent="no"/>
                 <xsl:template match="/"><h1><xsl:value-of select="$title"/>: <xsl:value-of select="entry/form"/></h1>
                   <xsl:result-document href="form.txt" method="text"><xsl:value-of select="entry/form"/></xsl:result-document>
                 </xsl:template>
               </xsl:stylesheet>"#
                .to_vec(),
        )
        .unwrap();
    let body = serde_json::json!({
        "stylesheet": {"database": "dict", "path": "e/html.xsl"},
        "source": {"database": "dict", "path": "e/1.xml"},
        "parameters": {"title": "Headword"},
    });
    let json = [("content-type", "application/json")];

    // The principal result as it is, with its media type.
    let r = call(
        &s,
        "POST",
        "/v1/transform",
        &a,
        &json,
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.content_type, "text/html; charset=utf-8");
    assert!(
        r.text().contains("<h1>Headword: water</h1>"),
        "{}",
        r.text()
    );

    // Every result.
    let r = call(
        &s,
        "POST",
        "/v1/transform?results=all",
        &a,
        &json,
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let results = r.json()["results"].as_array().unwrap().clone();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["href"], "");
    assert_eq!(results[1]["href"], "form.txt");
    assert_eq!(results[1]["method"], "text");
    assert_eq!(results[1]["data"], "water");

    // A sent stylesheet over a sent source; errors as for queries.
    let r = call(
        &s,
        "POST",
        "/v1/transform",
        &a,
        &json,
        serde_json::json!({
            "stylesheet": {"database": "dict", "path": "e/draft.xsl", "text":
                "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'><xsl:output method='text'/><xsl:template match='/'><xsl:value-of select='count(//x)'/></xsl:template></xsl:stylesheet>"},
            "source": {"text": "<r><x/><x/></r>"},
        })
        .to_string()
        .into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.content_type, "text/plain; charset=utf-8");
    assert_eq!(r.text(), "2");

    let r = call(
        &s,
        "POST",
        "/v1/transform",
        &a,
        &json,
        serde_json::json!({"stylesheet": {"database": "dict", "path": "e/missing.xsl"}})
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text());
    assert_eq!(r.json()["code"], "urdr:RES0001");

    // Messages come with every result, and with the error when one stops
    // the run; xsl:assert is checked when asked.
    let messages = |assertions: bool| {
        serde_json::json!({
            "stylesheet": {"database": "dict", "path": "e/m.xsl", "text":
                "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'><xsl:template name='xsl:initial-template'><xsl:message>one</xsl:message><xsl:assert test='false()'>two</xsl:assert><r/></xsl:template></xsl:stylesheet>"},
            "assertions": assertions,
        })
        .to_string()
        .into_bytes()
    };
    let r = call(
        &s,
        "POST",
        "/v1/transform?results=all",
        &a,
        &json,
        messages(false),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.json()["messages"], serde_json::json!(["one"]));
    let r = call(
        &s,
        "POST",
        "/v1/transform?results=all",
        &a,
        &json,
        messages(true),
    )
    .await;
    assert_eq!(r.json()["code"], "err:XTMM9001", "{}", r.text());
    assert_eq!(r.json()["messages"], serde_json::json!(["one", "two"]));

    // `cores`, as for a query.
    let mut one_thread: serde_json::Value = serde_json::from_slice(&messages(false)).unwrap();
    one_thread["cores"] = 1.into();
    let r = call(
        &s,
        "POST",
        "/v1/transform?results=all",
        &a,
        &json,
        one_thread.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.json()["messages"], serde_json::json!(["one"]));

    // Not JSON: refused, as for queries.
    let r = call(
        &s,
        "POST",
        "/v1/transform",
        &a,
        &[("content-type", "text/plain")],
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // A reader without grants may not read the stylesheet.
    let r = call(
        &s,
        "POST",
        "/v1/transform",
        &basic("reader", PASSWORD),
        &json,
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text());
}

#[tokio::test]
async fn documents_are_checked_against_their_schema() {
    let s = setup();
    let a = admin();
    let session = s.engine.session("admin");
    session.create_database("dict").unwrap();
    session.create_collection("dict", "c").unwrap();
    let store = |path: &str, text: &str| {
        session
            .store_document(
                "dict",
                path,
                urdr_engine::StoreMode::Upsert,
                text.as_bytes().to_vec(),
            )
            .unwrap();
    };
    store(
        "c/s.xsd",
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="list"><xs:complexType><xs:sequence>
               <xs:element name="n" type="xs:integer" maxOccurs="unbounded"/>
             </xs:sequence></xs:complexType></xs:element></xs:schema>"#,
    );
    let head = r#"<list xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="s.xsd">"#;
    store("c/good.xml", &format!("{head}<n>1</n></list>"));
    let json = [("content-type", "application/json")];
    let check = |body: serde_json::Value| {
        call(
            &s,
            "POST",
            "/v1/validate",
            &a,
            &json,
            body.to_string().into_bytes(),
        )
    };

    // A stored document.
    let r = check(serde_json::json!({"database": "dict", "path": "c/good.xml"})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.json()["status"], "valid");
    assert_eq!(r.json()["schemas"], serde_json::json!(["/dict/c/s.xsd"]));

    // A sent text, as if stored at the path.
    let r = check(serde_json::json!({"database": "dict", "path": "c/new.xml",
        "text": format!("{head}<n>1</n><n>x</n></list>")}))
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.json()["status"], "invalid");
    assert_eq!(r.json()["issues"][0]["path"], "/list[1]/n[2]");

    // A schema named in the request; none at all.
    let r = check(serde_json::json!({"database": "dict", "path": "c/new.xml",
        "text": "<list><n>2</n></list>", "schema": "/dict/c/s.xsd"}))
    .await;
    assert_eq!(r.json()["status"], "valid", "{}", r.text());
    let r = check(serde_json::json!({"database": "dict", "path": "c/new.xml", "text": "<list/>"}))
        .await;
    assert_eq!(r.json()["status"], "no-schema");
    assert!(
        r.json()["note"]
            .as_str()
            .unwrap()
            .contains("names no schema")
    );

    // Errors.
    let r = check(serde_json::json!({"database": "dict", "path": "c/missing.xml"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text());
    let r =
        check(serde_json::json!({"database": "dict", "path": "c/new.xml", "text": "<list>"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["code"], "urdr:DOC0001");
}

/// Database `dict` with collection `c` holding `c/a.xml` = `<a/>`.
async fn dict(s: &Setup) {
    let a = admin();
    call(s, "PUT", "/v1/databases/dict", &a, &[], vec![]).await;
    call(
        s,
        "PUT",
        "/v1/databases/dict/collections/c",
        &a,
        &[],
        vec![],
    )
    .await;
    let ct = (header::CONTENT_TYPE.as_str(), "application/xml");
    let stored = call(s, "PUT", &doc_uri("a.xml"), &a, &[ct], b"<a/>".to_vec()).await;
    assert_eq!(stored.status, StatusCode::NO_CONTENT);
}

fn doc_uri(name: &str) -> String {
    format!("/v1/databases/dict/documents/c/{name}")
}

/// Begins a transaction on `database` as `auth`; returns its id.
async fn begin(s: &Setup, auth: &str, database: &str) -> String {
    let uri = format!("/v1/databases/{database}/transactions");
    let begun = call(s, "POST", &uri, auth, &[], vec![]).await;
    assert_eq!(begun.status, StatusCode::CREATED, "{}", begun.text());
    begun.json()["id"].as_str().unwrap().to_owned()
}

/// A request as admin, in transaction `txn` unless it is empty.
async fn step(s: &Setup, method: &str, uri: &str, txn: &str, body: &[u8]) -> Answer {
    let mut headers = vec![];
    if !txn.is_empty() {
        headers.push(("urdr-transaction", txn));
    }
    if method == "PUT" {
        headers.push((header::CONTENT_TYPE.as_str(), "application/xml"));
    }
    if uri == "/v1/query" {
        headers.push((header::CONTENT_TYPE.as_str(), "application/json"));
    }
    call(s, method, uri, &admin(), &headers, body.to_vec()).await
}

fn query_body(query: &str) -> Vec<u8> {
    serde_json::json!({ "query": query })
        .to_string()
        .into_bytes()
}

#[tokio::test]
async fn transactions_group_requests_until_they_commit() {
    let s = setup();
    dict(&s).await;
    let t = begin(&s, &admin(), "dict").await;
    let stored = step(&s, "PUT", &doc_uri("b.xml"), &t, b"<b/>").await;
    assert_eq!(stored.status, StatusCode::NO_CONTENT, "{}", stored.text());
    let edit = query_body("insert node <x/> into doc('dict/c/a.xml')/a");
    let edited = step(&s, "POST", "/v1/query", &t, &edit).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text());
    assert_eq!(edited.documents_changed.as_deref(), Some("1"));
    // The transaction sees its steps; others do not.
    assert_eq!(
        step(&s, "GET", &doc_uri("b.xml"), &t, b"").await.text(),
        "<b/>"
    );
    let outside = step(&s, "GET", &doc_uri("b.xml"), "", b"").await;
    assert_eq!(outside.status, StatusCode::NOT_FOUND);
    assert_eq!(
        step(&s, "GET", &doc_uri("a.xml"), "", b"").await.text(),
        "<a/>"
    );
    let commit = format!("/v1/transactions/{t}/commit");
    let committed = call(&s, "POST", &commit, &admin(), &[], vec![]).await;
    assert_eq!(
        committed.status,
        StatusCode::NO_CONTENT,
        "{}",
        committed.text()
    );
    assert_eq!(
        step(&s, "GET", &doc_uri("a.xml"), "", b"").await.text(),
        "<a><x/></a>"
    );
    assert_eq!(
        step(&s, "GET", &doc_uri("b.xml"), "", b"").await.text(),
        "<b/>"
    );
    // It is over.
    let again = call(&s, "POST", &commit, &admin(), &[], vec![]).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert_eq!(again.json()["code"], "urdr:TXN0003");
    let late = step(&s, "GET", &doc_uri("a.xml"), &t, b"").await;
    assert_eq!(late.status, StatusCode::NOT_FOUND);
    assert_eq!(late.json()["code"], "urdr:TXN0003");
    // Queries outside transactions report their changes too.
    let read = step(&s, "POST", "/v1/query", "", &query_body("1")).await;
    assert_eq!(read.documents_changed.as_deref(), Some("0"));
    let put = query_body("fn:put(<p/>, 'dict/c/p.xml'), urdr:delete-document('dict/c/b.xml')");
    let saved = step(&s, "POST", "/v1/query", "", &put).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    assert_eq!(saved.documents_changed.as_deref(), Some("2"));
    assert_eq!(
        step(&s, "GET", &doc_uri("p.xml"), "", b"").await.text(),
        "<p/>"
    );
}

/// A binary resource stored in a transaction is seen by the transaction
/// alone, and by everyone once it commits; a rollback throws it away.
#[tokio::test]
async fn binary_resources_are_steps_of_a_transaction() {
    let s = setup();
    dict(&s).await;
    let png: &[u8] = &[0x89, b'P', b'N', b'G', 0, 1, 2, 0xff];
    let put = |txn: String, name: &'static str| {
        let s = &s;
        async move {
            let headers = [
                ("urdr-transaction", txn.as_str()),
                (header::CONTENT_TYPE.as_str(), "image/png"),
            ];
            call(s, "PUT", &doc_uri(name), &admin(), &headers, png.to_vec()).await
        }
    };
    let t = begin(&s, &admin(), "dict").await;
    let stored = put(t.clone(), "logo.png").await;
    assert_eq!(stored.status, StatusCode::NO_CONTENT, "{}", stored.text());
    let inside = step(&s, "GET", &doc_uri("logo.png"), &t, b"").await;
    assert_eq!(inside.status, StatusCode::OK);
    assert_eq!(inside.content_type, "application/octet-stream");
    assert_eq!(inside.body, png);
    let outside = step(&s, "GET", &doc_uri("logo.png"), "", b"").await;
    assert_eq!(outside.status, StatusCode::NOT_FOUND);
    let commit = format!("/v1/transactions/{t}/commit");
    let committed = call(&s, "POST", &commit, &admin(), &[], vec![]).await;
    assert_eq!(committed.status, StatusCode::NO_CONTENT);
    assert_eq!(
        step(&s, "GET", &doc_uri("logo.png"), "", b"").await.body,
        png
    );

    let t = begin(&s, &admin(), "dict").await;
    let stored = put(t.clone(), "other.png").await;
    assert_eq!(stored.status, StatusCode::NO_CONTENT, "{}", stored.text());
    let rollback = format!("/v1/transactions/{t}");
    let answer = call(&s, "DELETE", &rollback, &admin(), &[], vec![]).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let gone = step(&s, "GET", &doc_uri("other.png"), "", b"").await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

/// A listing in a transaction shows what the transaction sees (decision
/// `xml-export`), so a script reads the database at one moment.
#[tokio::test]
async fn listings_are_steps_of_a_transaction() {
    let s = setup();
    dict(&s).await;
    let t = begin(&s, &admin(), "dict").await;
    // Others store and create after the transaction began.
    let later = step(&s, "PUT", &doc_uri("later.xml"), "", b"<l/>").await;
    assert_eq!(later.status, StatusCode::NO_CONTENT);
    let created = step(&s, "PUT", "/v1/databases/dict/collections/new", "", b"").await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    let mine = step(&s, "PUT", &doc_uri("mine.xml"), &t, b"<m/>").await;
    assert_eq!(mine.status, StatusCode::NO_CONTENT);
    let names = |a: &Answer| -> Vec<String> {
        a.json()["resources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let inside = step(&s, "GET", "/v1/databases/dict/collections/c", &t, b"").await;
    assert_eq!(names(&inside), ["a.xml", "mine.xml"]);
    let all = step(&s, "GET", "/v1/databases/dict/collections", &t, b"").await;
    assert_eq!(all.json(), serde_json::json!(["c"]));
    let outside = step(&s, "GET", "/v1/databases/dict/collections/c", "", b"").await;
    assert_eq!(names(&outside), ["a.xml", "later.xml"]);
    let all = step(&s, "GET", "/v1/databases/dict/collections", "", b"").await;
    assert_eq!(all.json(), serde_json::json!(["c", "new"]));
}

#[tokio::test]
async fn rollback_throws_every_step_away() {
    let s = setup();
    dict(&s).await;
    let t = begin(&s, &admin(), "dict").await;
    let deleted = step(&s, "DELETE", &doc_uri("a.xml"), &t, b"").await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let rollback = format!("/v1/transactions/{t}");
    for _ in 0..2 {
        let answer = call(&s, "DELETE", &rollback, &admin(), &[], vec![]).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
    }
    assert_eq!(
        step(&s, "GET", &doc_uri("a.xml"), "", b"").await.text(),
        "<a/>"
    );
}

#[tokio::test]
async fn the_second_writer_gets_a_conflict() {
    let s = setup();
    dict(&s).await;
    let first = begin(&s, &admin(), "dict").await;
    let second = begin(&s, &admin(), "dict").await;
    let mine = step(&s, "PUT", &doc_uri("a.xml"), &first, b"<one/>").await;
    assert_eq!(mine.status, StatusCode::NO_CONTENT);
    let theirs = step(&s, "PUT", &doc_uri("a.xml"), &second, b"<two/>").await;
    assert_eq!(theirs.status, StatusCode::CONFLICT);
    assert_eq!(theirs.json()["code"], "urdr:TXN0001");
    // The conflict rolled the second transaction back.
    let after = step(&s, "GET", &doc_uri("a.xml"), &second, b"").await;
    assert_eq!(after.json()["code"], "urdr:TXN0003");
    let commit = format!("/v1/transactions/{first}/commit");
    let committed = call(&s, "POST", &commit, &admin(), &[], vec![]).await;
    assert_eq!(committed.status, StatusCode::NO_CONTENT);
    assert_eq!(
        step(&s, "GET", &doc_uri("a.xml"), "", b"").await.text(),
        "<one/>"
    );
}

#[tokio::test]
async fn a_transaction_belongs_to_its_user_and_database() {
    let s = setup();
    dict(&s).await;
    call(&s, "PUT", "/v1/databases/other", &admin(), &[], vec![]).await;
    let missing = call(
        &s,
        "POST",
        "/v1/databases/nope/transactions",
        &admin(),
        &[],
        vec![],
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["code"], "urdr:RES0001");
    let t = begin(&s, &admin(), "dict").await;
    let elsewhere = step(
        &s,
        "PUT",
        "/v1/databases/other/documents/x.xml",
        &t,
        b"<x/>",
    )
    .await;
    assert_eq!(elsewhere.status, StatusCode::BAD_REQUEST);
    assert_eq!(elsewhere.json()["code"], "urdr:TXN0002");
    // Another user cannot use it, nor commit or roll it back.
    let reader = basic("reader", PASSWORD);
    let headers = [("urdr-transaction", t.as_str())];
    let used = call(&s, "GET", &doc_uri("a.xml"), &reader, &headers, vec![]).await;
    assert_eq!(used.status, StatusCode::NOT_FOUND);
    assert_eq!(used.json()["code"], "urdr:TXN0003");
    let commit = format!("/v1/transactions/{t}/commit");
    let theirs = call(&s, "POST", &commit, &reader, &[], vec![]).await;
    assert_eq!(theirs.status, StatusCode::NOT_FOUND);
    let rollback = format!("/v1/transactions/{t}");
    let theirs = call(&s, "DELETE", &rollback, &reader, &[], vec![]).await;
    assert_eq!(theirs.status, StatusCode::NO_CONTENT);
    // Still open for its owner.
    let stored = step(&s, "PUT", &doc_uri("b.xml"), &t, b"<b/>").await;
    assert_eq!(stored.status, StatusCode::NO_CONTENT);
    let committed = call(&s, "POST", &commit, &admin(), &[], vec![]).await;
    assert_eq!(committed.status, StatusCode::NO_CONTENT);
    // A user holds at most 16 at once.
    for _ in 0..urdr_http_api::txn::MAX_TRANSACTIONS_PER_USER {
        begin(&s, &admin(), "dict").await;
    }
    let one_more = call(
        &s,
        "POST",
        "/v1/databases/dict/transactions",
        &admin(),
        &[],
        vec![],
    )
    .await;
    assert_eq!(one_more.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(one_more.json()["code"], "urdr:HTTP0010");
}

#[tokio::test]
async fn the_health_check_needs_no_login() {
    let s = setup();
    let a = call(&s, "GET", "/v1/health", "", &[], vec![]).await;
    assert_eq!(a.status, StatusCode::OK);
    assert_eq!(a.content_type, "application/json");
    assert_eq!(a.json(), serde_json::json!({ "status": "ok" }));
    // A wrong login does not matter either, and says nothing more.
    let wrong = basic("admin", "not the password");
    let a = call(&s, "GET", "/v1/health", &wrong, &[], vec![]).await;
    assert_eq!(a.status, StatusCode::OK);
    let head = call(&s, "HEAD", "/v1/health", "", &[], vec![]).await;
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
    // Other routes still need one.
    let a = call(&s, "GET", "/v1/databases", "", &[], vec![]).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED);
}

/// `query` with `?output=raw`, in transaction `txn` unless it is empty.
async fn raw(s: &Setup, txn: &str, query: &str) -> Answer {
    let mut headers = vec![
        ("content-type", "application/json"),
        // Ignored: a raw answer has the query's media type.
        ("accept", "application/json"),
    ];
    if !txn.is_empty() {
        headers.push(("urdr-transaction", txn));
    }
    call(
        s,
        "POST",
        "/v1/query?output=raw",
        &admin(),
        &headers,
        query_body(query),
    )
    .await
}

#[tokio::test]
async fn raw_output_is_what_the_query_declares() {
    let s = setup();
    let page = raw(
        &s,
        "",
        r#"declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
           declare option output:method "html";
           declare option output:html-version "5";
           <html><body><p>všemír</p></body></html>"#,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text());
    assert_eq!(page.content_type, "text/html; charset=UTF-8");
    assert!(
        page.text().starts_with("<!DOCTYPE html>"),
        "{}",
        page.text()
    );
    assert!(page.text().contains("<p>všemír</p>"), "{}", page.text());
    assert_eq!(page.headers["x-content-type-options"], "nosniff");
    assert_eq!(page.headers["content-security-policy"], "sandbox");
    assert_eq!(page.documents_changed.as_deref(), Some("0"));

    let text = raw(
        &s,
        "",
        r#"declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
           declare option output:method "text";
           declare option output:item-separator "&#10;";
           ("a", "b")"#,
    )
    .await;
    assert_eq!(text.content_type, "text/plain; charset=UTF-8");
    assert_eq!(text.text(), "a\nb");

    // Without a declaration, XML; without `output`, JSON as before.
    let xml = raw(&s, "", "<a/>, <b/>").await;
    assert_eq!(xml.content_type, "application/xml; charset=UTF-8");
    assert_eq!(xml.text(), "<a/><b/>");
    let json = query(
        &s,
        "application/json",
        serde_json::json!({ "query": "<a/>" }),
    )
    .await;
    assert_eq!(json.json(), serde_json::json!([{ "a": "" }]));

    // A serialization error, and an unknown output.
    let lone = raw(&s, "", "<e a='1'/>/@a").await;
    assert_eq!(lone.status, StatusCode::BAD_REQUEST, "{}", lone.text());
    assert_eq!(lone.json()["code"], "err:SENR0001");
    let a = call(
        &s,
        "POST",
        "/v1/query?output=html",
        &admin(),
        &[("content-type", "application/json")],
        query_body("1"),
    )
    .await;
    assert_eq!(a.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn raw_output_in_a_transaction() {
    let s = setup();
    dict(&s).await;
    let t = begin(&s, &admin(), "dict").await;
    let edited = raw(&s, &t, "insert node <x/> into doc('dict/c/a.xml')/a").await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text());
    assert_eq!(edited.documents_changed.as_deref(), Some("1"));
    let seen = raw(&s, &t, "doc('dict/c/a.xml')").await;
    assert_eq!(seen.text(), "<a><x/></a>");
}

#[tokio::test]
async fn the_health_check_is_not_counted() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dir = tempfile::tempdir().unwrap();
    let access = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let engine = Engine::open(dir.path(), Arc::clone(&access)).unwrap();
    let api = Api::new(engine, access, b"key".to_vec(), 1 << 20, Default::default());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let service = api.service().observed({
        let seen = Arc::clone(&seen);
        Arc::new(move |r: &urdr_http_api::log::Record| seen.lock().unwrap().push(r.status))
    });
    let (mut client, server) = tokio::io::duplex(64 << 10);
    tokio::spawn(async move { service.serve(server, None, None).await });
    client
        .write_all(
            b"GET /v1/health HTTP/1.1\r\nHost: x\r\n\r\n\
              GET /v1/databases HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    assert!(answer.contains(r#"{"status":"ok"}"#), "{answer}");
    assert!(answer.contains("HTTP/1.1 401"), "{answer}");
    // Only the second request was counted.
    assert_eq!(*seen.lock().unwrap(), [401]);
}

/// A query that finds the memory all queries share used up answers `503`
/// with `urdr:LIMT0005` (decision `query-memory-budget`).
#[tokio::test]
async fn a_query_over_the_servers_memory_budget_is_503() {
    let dir = tempfile::tempdir().unwrap();
    let access = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let engine = Engine::open(dir.path(), Arc::clone(&access))
        .unwrap()
        .with_query_memory_budget(Some(256 << 10));
    let api = Api::new(
        engine.clone(),
        access,
        b"fake key".to_vec(),
        1 << 20,
        Default::default(),
    );
    let s = Setup {
        _dir: dir,
        engine,
        router: api.router(),
    };
    let r = query(
        &s,
        "application/json",
        serde_json::json!({
            "query": "count(reverse(for $i in 1 to 200000 return string($i)))"
        }),
    )
    .await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE, "{}", r.text());
    assert_eq!(r.json()["code"], "urdr:LIMT0005");
    let r = query(
        &s,
        "application/json",
        serde_json::json!({"query": "count(1 to 10)"}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
}

/// A query stops when its client goes away. The server runs one query at a
/// time here, so the next one gets an answer only if the first has ended.
#[tokio::test(flavor = "multi_thread")]
async fn an_abandoned_query_or_transformation_stops() {
    const ENDLESS: &str = "sum(for $i in 1 to 100000000000 return $i mod 7)";
    let dir = tempfile::tempdir().unwrap();
    let access = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    let engine = Engine::open(dir.path(), Arc::clone(&access))
        .unwrap()
        .with_max_running(1)
        // Only so that a failure of this test ends.
        .with_limits(urdr_engine::QueryLimits {
            time: Some(std::time::Duration::from_secs(60)),
            ..Default::default()
        });
    let session = engine.session("admin");
    session.create_database("d").unwrap();
    session.create_collection("d", "c").unwrap();
    let api = Api::new(
        engine.clone(),
        access,
        b"fake key".to_vec(),
        1 << 20,
        Default::default(),
    );
    let s = Setup {
        _dir: dir,
        engine,
        router: api.router(),
    };
    let stylesheet = format!(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
         <xsl:template name='xsl:initial-template'><xsl:value-of select='{ENDLESS}'/>\
         </xsl:template></xsl:stylesheet>"
    );
    let transform = serde_json::json!({
        "stylesheet": { "database": "d", "path": "c/a.xsl", "text": stylesheet }
    });
    let endless = [
        ("/v1/query", serde_json::json!({ "query": ENDLESS })),
        (
            "/v1/query?output=raw",
            serde_json::json!({ "query": ENDLESS }),
        ),
        ("/v1/transform", transform),
    ];
    let json = [("content-type", "application/json")];
    for (uri, body) in endless {
        let auth = admin();
        let request = call(&s, "POST", uri, &auth, &json, body.to_string().into());
        let gone = tokio::time::timeout(std::time::Duration::from_millis(500), request).await;
        assert!(gone.is_err(), "{uri} answered");
        let next = query(&s, "application/json", serde_json::json!({ "query": "1" }));
        let next = tokio::time::timeout(std::time::Duration::from_secs(30), next)
            .await
            .unwrap_or_else(|_| panic!("{uri} runs on without its client"));
        assert_eq!(next.status, StatusCode::OK);
    }
}
