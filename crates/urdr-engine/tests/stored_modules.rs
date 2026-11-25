//! `import module` of library modules stored in a database (decisions
//! `stored-modules` and `module-imports`, package MOD-01).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, OutputMethod, Privilege,
    QueryRequest, ScramCredential, Session, StoreMode,
};

const TEXT: &str = r#"xquery version "3.1";
module namespace t = "urn:edition:text";
import module namespace u = "urn:edition:util" at "util.xqm";
declare function t:title($s as xs:string) as xs:string { u:upper($s) || "!" };
"#;

const UTIL: &str = r#"module namespace u = "urn:edition:util";
declare function u:upper($s as xs:string) as xs:string { upper-case($s) };
"#;

const LETTER: &str = "<letter><from>Haller</from></letter>";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("ed").unwrap();
    for c in ["modules", "lib", "letters", "queries"] {
        a.create_collection("ed", c).unwrap();
    }
    module(&e, "modules/text.xqm", TEXT);
    module(&e, "modules/util.xqm", UTIL);
    a.store_document(
        "ed",
        "letters/1.xml",
        StoreMode::Upsert,
        LETTER.as_bytes().to_vec(),
    )
    .unwrap();
    (dir, e)
}

fn module(e: &Engine, path: &str, text: &str) {
    e.session("admin")
        .store_binary("ed", path, StoreMode::Upsert, text.as_bytes().to_vec())
        .unwrap();
}

fn run_in(s: &Session, query: &str, context: Option<&str>) -> Result<Vec<String>, EngineError> {
    let request = QueryRequest {
        query: query.into(),
        output_method: Some(OutputMethod::Json),
        context: context.map(|p| DocumentRef {
            database: "ed".into(),
            path: p.into(),
        }),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

fn run(s: &Session, query: &str) -> Result<Vec<String>, EngineError> {
    run_in(s, query, None)
}

fn error(r: Result<Vec<String>, EngineError>) -> String {
    let e = r.unwrap_err();
    format!("{} {}", e.code, e.message)
}

const CALL: &str = r#"t:title("letter")"#;

fn import(at: &str) -> String {
    format!(r#"import module namespace t = "urn:edition:text" at "{at}"; {CALL}"#)
}

#[test]
fn a_stored_module_and_its_relative_import_load() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    assert_eq!(
        run(&a, &import("/ed/modules/text.xqm")).unwrap(),
        [r#""LETTER!""#]
    );
    assert_eq!(
        run(&a, &import("urdr:/ed/modules/text.xqm")).unwrap(),
        [r#""LETTER!""#]
    );
}

#[test]
fn relative_locations_climb_collections() {
    let (_dir, e) = engine();
    module(
        &e,
        "modules/text.xqm",
        &TEXT.replace(r#"at "util.xqm""#, r#"at "../lib/util.xqm""#),
    );
    module(
        &e,
        "lib/util.xqm",
        &UTIL.replace("upper-case", "lower-case"),
    );
    let a = e.session("admin");
    assert_eq!(
        run(&a, &import("/ed/modules/text.xqm")).unwrap(),
        [r#""letter!""#]
    );
}

#[test]
fn modules_may_import_each_other_and_span_files() {
    let (_dir, e) = engine();
    module(
        &e,
        "modules/a.xqm",
        r#"module namespace a = "urn:a";
           import module namespace b = "urn:b" at "b.xqm";
           declare function a:even($n) { if ($n = 0) then true() else b:odd($n - 1) };"#,
    );
    module(
        &e,
        "modules/b.xqm",
        r#"module namespace b = "urn:b";
           import module namespace a = "urn:a" at "a.xqm";
           declare function b:odd($n) { if ($n = 0) then false() else a:even($n - 1) };"#,
    );
    module(
        &e,
        "modules/b2.xqm",
        r#"module namespace b = "urn:b";
           declare function b:two() { 2 };"#,
    );
    let a = e.session("admin");
    assert_eq!(
        run(
            &a,
            r#"import module namespace a = "urn:a" at "/ed/modules/a.xqm";
               a:even(10)"#
        )
        .unwrap(),
        ["true"]
    );
    assert_eq!(
        run(
            &a,
            r#"import module namespace b = "urn:b" at "/ed/modules/b.xqm", "/ed/modules/b2.xqm";
               b:odd(3), b:two()"#
        )
        .unwrap(),
        ["true", "2"]
    );
}

#[test]
fn a_module_that_cannot_be_loaded_says_why() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let cases = [
        ("/ed/modules/none.xqm", "/ed/modules/none.xqm is not stored"),
        ("/ed/letters/1.xml", "is an XML document"),
        ("https://example.org/text.xqm", "not in the server"),
        (
            "xmldb:exist:///db/apps/ed/text.xqm",
            "is an eXist-db location",
        ),
        ("modules/text.xqm", "is relative"),
    ];
    for (at, why) in cases {
        let message = error(run(&a, &import(at)));
        assert!(message.starts_with("err:XQST0059"), "{at}: {message}");
        assert!(message.contains(why), "{at}: {message}");
    }
    let message = error(run(
        &a,
        r#"import module namespace t = "urn:edition:text"; 1"#,
    ));
    assert!(message.starts_with("err:XQST0059"), "{message}");
    assert!(
        message.contains("name the module with a location"),
        "{message}"
    );
    // The module found has another namespace.
    let message = error(run(
        &a,
        r#"import module namespace t = "urn:other" at "/ed/modules/text.xqm"; 1"#,
    ));
    assert!(message.starts_with("err:XQST0059"), "{message}");
}

#[test]
fn relative_locations_in_a_query_use_its_base_uri_then_its_context_document() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    // The declared base URI names a place in the server.
    let q = format!(
        r#"declare base-uri "/ed/queries/";
           import module namespace t = "urn:edition:text" at "../modules/text.xqm"; {CALL}"#
    );
    assert_eq!(run(&a, &q).unwrap(), [r#""LETTER!""#]);
    // Otherwise the context document's path.
    assert_eq!(
        run_in(&a, &import("../modules/text.xqm"), Some("letters/1.xml")).unwrap(),
        [r#""LETTER!""#]
    );
    // A base URI elsewhere is passed over for the context document.
    let q = format!(
        r#"declare base-uri "http://example.org/";
           import module namespace t = "urn:edition:text" at "../modules/text.xqm"; {CALL}"#
    );
    assert_eq!(
        run_in(&a, &q, Some("letters/1.xml")).unwrap(),
        [r#""LETTER!""#]
    );
}

#[test]
fn a_kept_plan_follows_the_context_document() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    a.create_collection("ed", "other").unwrap();
    a.store_document(
        "ed",
        "other/2.xml",
        StoreMode::Upsert,
        LETTER.as_bytes().to_vec(),
    )
    .unwrap();
    module(
        &e,
        "other/text.xqm",
        &TEXT.replace(r#"|| "!""#, r#"|| "?""#),
    );
    module(&e, "other/util.xqm", UTIL);
    let q = import("text.xqm");
    assert_eq!(
        run_in(&a, &q, Some("letters/1.xml"))
            .unwrap_err()
            .code
            .local_name,
        "XQST0059"
    );
    // Same text, another context document: another module.
    assert_eq!(
        run_in(&a, &q, Some("other/2.xml")).unwrap(),
        [r#""LETTER?""#]
    );
    let q = import("../modules/text.xqm");
    assert_eq!(
        run_in(&a, &q, Some("letters/1.xml")).unwrap(),
        [r#""LETTER!""#]
    );
    assert_eq!(
        run_in(&a, &q, Some("other/2.xml")).unwrap(),
        [r#""LETTER!""#]
    );
}

#[test]
fn a_changed_module_takes_effect_on_the_next_run() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let q = import("/ed/modules/text.xqm");
    assert_eq!(run(&a, &q).unwrap(), [r#""LETTER!""#]);
    assert_eq!(run(&a, &q).unwrap(), [r#""LETTER!""#]);
    // A module the first one imports changes.
    module(
        &e,
        "modules/util.xqm",
        &UTIL.replace("upper-case", "lower-case"),
    );
    assert_eq!(run(&a, &q).unwrap(), [r#""letter!""#]);
    // A deleted module is missed at once.
    a.delete_document("ed", "modules/util.xqm").unwrap();
    let message = error(run(&a, &q));
    assert!(
        message.contains("/ed/modules/util.xqm is not stored"),
        "{message}"
    );
}

#[test]
fn loading_a_module_needs_read_on_it() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    a.create_user("reader", "reader password").unwrap();
    a.grant_user(
        "reader",
        Grant::Collection {
            database: "ed".into(),
            collection: "letters".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let reader = e.session("reader");
    let q = import("/ed/modules/text.xqm");
    // The administrator's kept plan is not handed to a user who may not
    // read the modules.
    run(&a, &q).unwrap();
    let message = error(run(&reader, &q));
    assert!(message.starts_with("err:XQST0059"), "{message}");
    assert!(message.contains("may not read"), "{message}");

    let modules = Grant::Collection {
        database: "ed".into(),
        collection: "modules".into(),
        privilege: Privilege::Read,
    };
    a.grant_user("reader", modules.clone()).unwrap();
    assert_eq!(run(&reader, &q).unwrap(), [r#""LETTER!""#]);
    // Taking the grant away takes effect on the next run, plan kept or not.
    a.revoke_user("reader", &modules).unwrap();
    assert!(error(run(&reader, &q)).starts_with("err:XQST0059"));
}

#[test]
fn an_error_in_a_module_names_its_place_and_points_at_the_import() {
    let (_dir, e) = engine();
    module(
        &e,
        "modules/util.xqm",
        "module namespace u = \"urn:edition:util\";\n\ndeclare function u:upper($s) { $nope };\n",
    );
    let a = e.session("admin");
    let q = import("/ed/modules/text.xqm");
    let err = run(&a, &q).unwrap_err();
    assert_eq!(err.code.local_name, "XPST0008", "{}", err.message);
    assert!(
        err.message
            .starts_with("in module /ed/modules/util.xqm, line 3, column"),
        "{}",
        err.message
    );
    // The span is the query's own import.
    let (start, end) = err.span.unwrap();
    assert_eq!(&q[start as usize..end as usize][..13], "import module");
}

#[test]
fn load_xquery_module_reads_stored_modules_too() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let q = r#"let $m := load-xquery-module("urn:edition:text",
                 map { "location-hints": "/ed/modules/text.xqm" })
               return $m?functions(QName("urn:edition:text", "title"))?1("letter")"#;
    assert_eq!(run(&a, q).unwrap(), [r#""LETTER!""#]);
    let q = r#"load-xquery-module("urn:edition:text",
                 map { "location-hints": "/ed/modules/none.xqm" })"#;
    let message = error(run(&a, q));
    assert!(message.starts_with("err:FOQM0002"), "{message}");
    assert!(message.contains("is not stored"), "{message}");
}

/// The users of the trust tests: `dev` writes `modules` and reads
/// `letters`; `reader` reads `letters` and `modules`.
fn team(e: &Engine) {
    let a = e.session("admin");
    let grant = |user: &str, collection: &str, privilege: Privilege| {
        a.grant_user(
            user,
            Grant::Collection {
                database: "ed".into(),
                collection: collection.into(),
                privilege,
            },
        )
        .unwrap();
    };
    for u in ["dev", "reader"] {
        a.create_user(u, &format!("{u} password")).unwrap();
        grant(u, "letters", Privilege::Read);
    }
    grant("dev", "modules", Privilege::Write);
    grant("reader", "modules", Privilege::Read);
}

#[test]
fn an_application_only_administrators_change_runs_for_everyone() {
    let (_dir, e) = engine();
    team(&e);
    let a = e.session("admin");
    a.create_collection("ed", "apps").unwrap();
    module(&e, "apps/text.xqm", TEXT);
    module(&e, "apps/util.xqm", UTIL);
    a.grant_user(
        "reader",
        Grant::Collection {
            database: "ed".into(),
            collection: "apps".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let q = import("/ed/apps/text.xqm");
    for user in ["admin", "reader"] {
        assert_eq!(
            run(&e.session(user), &q).unwrap(),
            [r#""LETTER!""#],
            "{user}"
        );
    }
}

#[test]
fn a_developers_modules_run_for_users_with_fewer_privileges_only() {
    let (_dir, e) = engine();
    team(&e);
    let q = import("/ed/modules/text.xqm");
    // The reader holds nothing dev lacks; dev trusts their own code.
    assert_eq!(run(&e.session("reader"), &q).unwrap(), [r#""LETTER!""#]);
    assert_eq!(run(&e.session("dev"), &q).unwrap(), [r#""LETTER!""#]);
    // An administrator imports only what only administrators change; an
    // administrator is told who.
    let message = error(run(&e.session("admin"), &q));
    assert!(message.starts_with("err:XQST0059"), "{message}");
    assert!(
        message.contains("/ed/modules/text.xqm may be changed by user dev without"),
        "{message}"
    );

    // The reader may read something dev may not: refused at once, even
    // with the plan kept, and without naming dev to a mere reader.
    let a = e.session("admin");
    a.create_collection("ed", "private").unwrap();
    let private = Grant::Collection {
        database: "ed".into(),
        collection: "private".into(),
        privilege: Privilege::Read,
    };
    a.grant_user("reader", private.clone()).unwrap();
    let message = error(run(&e.session("reader"), &q));
    assert!(
        message.contains("may be changed by someone without"),
        "{message}"
    );
    assert!(!message.contains("dev"), "{message}");
    a.revoke_user("reader", &private).unwrap();
    assert_eq!(run(&e.session("reader"), &q).unwrap(), [r#""LETTER!""#]);
}

#[test]
fn a_collection_everyone_writes_holds_modules_only_for_everyone() {
    let (_dir, e) = engine();
    team(&e);
    let a = e.session("admin");
    a.create_collection("ed", "shared").unwrap();
    module(&e, "shared/text.xqm", TEXT);
    module(&e, "shared/util.xqm", UTIL);
    a.create_role("everyone").unwrap();
    a.grant(
        "everyone",
        Grant::Collection {
            database: "ed".into(),
            collection: "shared".into(),
            privilege: Privilege::Write,
        },
    )
    .unwrap();
    a.create_user("guest", "guest password").unwrap();
    for u in ["guest", "reader"] {
        a.add_role(u, "everyone").unwrap();
    }
    let q = import("/ed/shared/text.xqm");
    // The guest has no privileges beyond everyone's.
    assert_eq!(run(&e.session("guest"), &q).unwrap(), [r#""LETTER!""#]);
    // The reader also reads letters, which the guest may not.
    let message = error(run(&e.session("reader"), &q));
    assert!(message.starts_with("err:XQST0059"), "{message}");
    assert!(error(run(&a, &q)).contains("users guest, reader"));
}
