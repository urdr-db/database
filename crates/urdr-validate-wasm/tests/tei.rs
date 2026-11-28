//! The TEI's `tei_all.xsd` is read in the browser and the editor, whose
//! files are parsed again each time a schema document names them. Its
//! namespaces import each other, so a document named twice must be
//! recognised by its URI, or the cycle is followed until the depth limit
//! stops it ("nested more than 64 documents deep"). The files in
//! `data/tei` have the real schema's import shape; nothing is fetched.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;

use urdr_validate_wasm::{Request, Status, validate};

const BASE: &str = "https://tei-c.org/Vault/P5/current/xml/tei/custom/schema/xsd/";

fn files() -> HashMap<String, String> {
    [
        ("tei_all.xsd", include_str!("data/tei/tei_all.xsd")),
        ("teix.xsd", include_str!("data/tei/teix.xsd")),
        ("xml.xsd", include_str!("data/tei/xml.xsd")),
    ]
    .into_iter()
    .map(|(n, t)| (format!("{BASE}{n}"), t.to_owned()))
    .collect()
}

fn check(document: &str) -> urdr_validate_wasm::Report {
    validate(&Request {
        document: document.to_owned(),
        base: "project:/letters/one.xml".to_owned(),
        schema: format!("{BASE}tei_all.xsd"),
        files: files(),
    })
    .unwrap()
}

#[test]
fn tei_all_xsd_with_its_import_cycle_is_usable() {
    let valid = check(r#"<TEI xmlns="http://www.tei-c.org/ns/1.0" xml:id="t1"><p>Hello</p></TEI>"#);
    assert_eq!(valid.status, Status::Valid, "{valid:?}");
    assert_eq!(valid.schemas.len(), 3, "{:?}", valid.schemas);
    let invalid = check(r#"<TEI xmlns="http://www.tei-c.org/ns/1.0"><q/></TEI>"#);
    assert_eq!(invalid.status, Status::Invalid, "{invalid:?}");
}
