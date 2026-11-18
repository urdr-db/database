//! Serialization tests: the XML and JSON methods, canonical XML and the
//! round trip of the fixtures (P1-01 and P1-04 acceptance).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::PathBuf;

use urdr_xdm::{AtomicValue, Item, NodeHandle, Sequence, XdmArray, XdmMap};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, canonical, serialize};

fn doc(xml: &str) -> NodeHandle {
    parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

fn xml(seq: &Sequence) -> String {
    let params = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    serialize(seq, &params).unwrap()
}

fn json(seq: &Sequence) -> Result<String, &'static str> {
    serialize(seq, &Params::for_method(Method::Json)).map_err(|e| e.code())
}

#[test]
fn xml_method() {
    let d = doc(
        "<?pi d?><a xmlns='u' xmlns:p='v' p:x='&lt;&quot;'><b xmlns=''>1 &amp; 2</b><c/><!--k--></a>",
    );
    assert_eq!(
        xml(&Sequence::one(d.clone())),
        "<?pi d?><a xmlns=\"u\" xmlns:p=\"v\" p:x=\"&lt;&quot;\"><b xmlns=\"\">1 &amp; 2</b><c/><!--k--></a>"
    );
    // A nested element brings the namespaces it needs.
    let b = d.children().nth(1).unwrap().children().nth(1).unwrap();
    assert_eq!(xml(&Sequence::one(b)), "<c xmlns=\"u\" xmlns:p=\"v\"/>");
    let atoms = Sequence::from(vec![
        Item::from(AtomicValue::integer(1)),
        Item::from(AtomicValue::string("a<b")),
    ]);
    assert_eq!(xml(&atoms), "1 a&lt;b");
    let with_decl = serialize(&Sequence::empty(), &Params::default()).unwrap();
    assert_eq!(with_decl, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let attr = d.children().nth(1).unwrap().attributes().next().unwrap();
    let err = serialize(&Sequence::one(attr), &Params::default()).unwrap_err();
    assert_eq!(err.code(), "SENR0001");
}

#[test]
fn json_method() {
    assert_eq!(json(&Sequence::empty()).unwrap(), "null");
    assert_eq!(
        json(&Sequence::one(AtomicValue::string("a/\"b\"\n"))).unwrap(),
        r#""a\/\"b\"\n""#
    );
    assert_eq!(
        json(&Sequence::one(AtomicValue::integer(42))).unwrap(),
        "42"
    );
    assert_eq!(
        json(&Sequence::one(AtomicValue::boolean(true))).unwrap(),
        "true"
    );
    assert_eq!(
        json(&Sequence::one(AtomicValue::double(f64::NAN))),
        Err("SERE0020")
    );
    let two = Sequence::from(vec![
        Item::from(AtomicValue::integer(1)),
        Item::from(AtomicValue::integer(2)),
    ]);
    assert_eq!(json(&two), Err("SERE0023"));
    let mut array = XdmArray::new();
    array.push(Sequence::one(AtomicValue::string("1")));
    array.push(Sequence::empty());
    let mut map = XdmMap::new();
    map.insert(AtomicValue::string("k"), Sequence::one(array));
    assert_eq!(json(&Sequence::one(map)).unwrap(), r#"{"k":["1",null]}"#);
    let d = doc("<entry num='1'><b>x</b></entry>");
    let entry = d.children().next().unwrap();
    // Attributes are written as their value (Urdr extension).
    let attr = entry.attributes().next().unwrap();
    assert_eq!(json(&Sequence::one(attr)).unwrap(), r#""1""#);
    assert_eq!(
        json(&Sequence::one(entry)).unwrap(),
        r#""<entry num=\"1\"><b>x<\/b><\/entry>""#
    );
}

#[test]
fn canonical_form() {
    let d = doc(
        "<?xml version='1.0'?>\n<!DOCTYPE a [<!ENTITY e 'v'>]>\n<?p?>\n<a b='2' xmlns:z='z' a='1' z:c='3'><x xmlns:z='z'/>&e;\r\n</a>\n<!--c-->",
    );
    assert_eq!(
        canonical(&d),
        "<?p?>\n<a xmlns:z=\"z\" a=\"1\" b=\"2\" z:c=\"3\"><x></x>v\n</a>\n<!--c-->"
    );
}

fn fixtures() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "xml"))
        .collect();
    files.sort();
    assert!(files.len() >= 2);
    files
}

#[test]
fn fixtures_round_trip() {
    for path in fixtures() {
        let bytes = std::fs::read(&path).unwrap();
        let first = parse_tree(&bytes, ParseOptions::default())
            .unwrap()
            .root_handle();
        let written = serialize(&Sequence::one(first.clone()), &Params::default()).unwrap();
        let second = parse_tree(written.as_bytes(), ParseOptions::default())
            .unwrap()
            .root_handle();
        assert_eq!(canonical(&first), canonical(&second), "{}", path.display());
        assert!(canonical(&first).len() > 1000);
    }
}
