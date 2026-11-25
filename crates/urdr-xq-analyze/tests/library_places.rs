//! Library modules with a place (package MOD-01, decision
//! `module-imports`): the resolver hears each importing module's static
//! base URI, a module's place becomes its base URI, and errors inside a
//! placed module name it.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;

use urdr_xq_analyze::{LibrarySource, ModuleResolver, StaticContext, analyze_program};
use urdr_xq_syntax::{Language, Version};

/// One request: the namespace, the locations and the base URI.
type Asked = (String, Vec<String>, Option<String>);

/// Modules by namespace, each at `/db/m/<local>.xqm`, recording every
/// request as `(namespace, locations, base)`.
#[derive(Default)]
struct Placed {
    asked: RefCell<Vec<Asked>>,
}

impl ModuleResolver for Placed {
    fn resolve(&self, _: &str, _: &[String]) -> Vec<String> {
        unreachable!("the analyzer asks for libraries with their places")
    }

    fn library(
        &self,
        namespace: &str,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<LibrarySource>, String> {
        self.asked.borrow_mut().push((
            namespace.to_owned(),
            locations.to_vec(),
            base.map(str::to_owned),
        ));
        let text = match namespace {
            "urn:a" => {
                r#"module namespace a = "urn:a";
                   import module namespace b = "urn:b" at "b.xqm";
                   declare function a:f() { b:g() };"#
            }
            "urn:b" => "module namespace b = \"urn:b\";\n\ndeclare function b:g() { $missing };",
            "urn:refused" => return Err("you may not read it".into()),
            _ => return Ok(Vec::new()),
        };
        let local = namespace.trim_start_matches("urn:");
        Ok(vec![LibrarySource {
            text: text.into(),
            location: Some(format!("/db/m/{local}.xqm")),
            base_uri: None,
        }])
    }
}

fn ctx() -> StaticContext {
    StaticContext::new(Language::XQuery, Version::V3_1)
}

#[test]
fn each_import_hears_its_modules_base_uri() {
    let placed = Placed::default();
    let q = r#"declare base-uri "/db/q/";
               import module namespace a = "urn:a" at "../m/a.xqm"; a:f()"#;
    let e = analyze_program(q, &ctx(), &placed).unwrap_err();
    let asked = placed.asked.borrow();
    assert_eq!(
        asked[0],
        (
            "urn:a".to_owned(),
            vec!["../m/a.xqm".to_owned()],
            Some("/db/q/".to_owned())
        )
    );
    // The library's own import resolves against the library's place.
    assert_eq!(
        asked[1],
        (
            "urn:b".to_owned(),
            vec!["b.xqm".to_owned()],
            Some("/db/m/a.xqm".to_owned())
        )
    );

    // `$missing` in b.xqm: named by place, line and column, and traced
    // back to the main module's import.
    assert_eq!(e.code(), "XPST0008");
    assert_eq!(e.module(), Some("urn:b"));
    assert_eq!(e.location(), Some("/db/m/b.xqm, line 3, column 27"));
    let import = e.import_span().unwrap();
    assert!(q[import.start as usize..].starts_with("import module namespace a"));
}

#[test]
fn a_resolver_s_reason_is_reported() {
    let e = analyze_program(
        r#"import module namespace r = "urn:refused" at "/db/r.xqm"; 1"#,
        &ctx(),
        &Placed::default(),
    )
    .unwrap_err();
    assert_eq!(e.code(), "XQST0059");
    assert!(
        e.message().ends_with(": you may not read it"),
        "{}",
        e.message()
    );
    // Not inside a module: no place, no import span.
    assert_eq!(
        (e.module(), e.location(), e.import_span()),
        (None, None, None)
    );
}

#[test]
fn a_query_without_a_base_uri_gives_none() {
    let placed = Placed::default();
    analyze_program(
        r#"import module namespace n = "urn:none" at "n.xqm"; 1"#,
        &ctx(),
        &placed,
    )
    .unwrap_err();
    assert_eq!(placed.asked.borrow()[0].2, None);
}
