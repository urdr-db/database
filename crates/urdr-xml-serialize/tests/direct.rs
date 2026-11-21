//! The direct XML-to-JSON mapping of the JSON method (decision
//! `xml-to-json`, work package P1-07).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::PathBuf;

use serde_json::{Value, json};
use urdr_xdm::{AtomicValue, NodeHandle, NodeKind, Sequence, XdmMap};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{JsonNodes, Method, Params, serialize};

fn doc(xml: &str) -> NodeHandle {
    parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

fn params(arrays: &[&str]) -> Params {
    Params {
        json_nodes: JsonNodes::Direct,
        json_arrays: arrays.iter().map(|s| (*s).to_owned()).collect(),
        ..Params::for_method(Method::Json)
    }
}

/// The direct mapping of `seq`, parsed back: it must be valid JSON.
fn direct(seq: Sequence, arrays: &[&str]) -> Value {
    let text = serialize(&seq, &params(arrays)).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

fn root(xml: &str) -> NodeHandle {
    doc(xml)
        .children()
        .find(|c| c.kind() == NodeKind::Element)
        .unwrap()
}

fn element(xml: &str) -> Value {
    direct(Sequence::one(root(xml)), &[])
}

#[test]
fn elements_attributes_and_text() {
    assert_eq!(element("<a/>"), json!({"a": ""}));
    assert_eq!(element("<a>x</a>"), json!({"a": "x"}));
    assert_eq!(element(r#"<a n="1"/>"#), json!({"a": {"@n": "1"}}));
    assert_eq!(
        element(r#"<a n="1" xml:lang="cs">dům</a>"#),
        json!({"a": {"@n": "1", "@xml:lang": "cs", "#text": "dům"}})
    );
    // Values stay strings.
    assert_eq!(element("<a><n>1</n></a>"), json!({"a": {"n": "1"}}));
}

#[test]
fn repeated_elements_become_arrays() {
    let xml = "<entry>\n  <form>a</form>\n  <num>1</num>\n  <form>b</form>\n</entry>";
    assert_eq!(
        element(xml),
        json!({"entry": {"form": ["a", "b"], "num": "1"}})
    );
    // Named in `arrays`: an array even when it occurs once.
    let xml = "<entry><sense>s</sense><num>1</num></entry>";
    assert_eq!(
        direct(Sequence::one(root(xml)), &["sense"]),
        json!({"entry": {"sense": ["s"], "num": "1"}})
    );
}

#[test]
fn mixed_content_keeps_text_and_parts() {
    let xml = "<example>Vidím <hi>nebe</hi> plné hvězd.</example>";
    assert_eq!(
        element(xml),
        json!({"example": {
            "#text": "Vidím nebe plné hvězd.",
            "#content": ["Vidím ", {"hi": "nebe"}, " plné hvězd."]
        }})
    );
    // Whitespace between elements is kept where the text around it is.
    let xml = r#"<p n="1">a <b>x</b> <i>y</i></p>"#;
    assert_eq!(
        element(xml),
        json!({"p": {
            "@n": "1",
            "#text": "a x y",
            "#content": ["a ", {"b": "x"}, " ", {"i": "y"}]
        }})
    );
}

#[test]
fn comments_instructions_and_namespaces_are_left_out() {
    let xml =
        r#"<t:a xmlns:t="urn:t" xmlns="urn:d"><!--c--><?p d?><b/><t:c>x<!--c-->y</t:c></t:a>"#;
    assert_eq!(element(xml), json!({"t:a": {"b": "", "t:c": "xy"}}));
}

#[test]
fn documents_and_other_nodes() {
    let d = doc("<?xml-stylesheet href='s'?>\n<!--c-->\n<r><a>1</a></r>");
    assert_eq!(direct(Sequence::one(d), &[]), json!({"r": {"a": "1"}}));
    let a = root("<a>x<!--note--></a>");
    let text = a.children().next().unwrap();
    let comment = a.children().nth(1).unwrap();
    assert_eq!(direct(Sequence::one(text), &[]), json!("x"));
    assert_eq!(direct(Sequence::one(comment), &[]), json!("note"));
    // Nodes inside maps are mapped too.
    let mut map = XdmMap::new();
    map.insert(AtomicValue::string("k"), Sequence::one(root("<a>1</a>")));
    assert_eq!(direct(Sequence::one(map), &[]), json!({"k": {"a": "1"}}));
}

#[test]
fn escaping_and_indentation() {
    let e = root("<a q='\"'>\\ / \t</a>");
    let text = serialize(&Sequence::one(e.clone()), &params(&[])).unwrap();
    assert_eq!(text, r##"{"a":{"@q":"\"","#text":"\\ \/ \t"}}"##);
    let indented = Params {
        indent: true,
        ..params(&[])
    };
    let e = root("<a><b>1</b><b>2</b></a>");
    assert_eq!(
        serialize(&Sequence::one(e), &indented).unwrap(),
        "{\n  \"a\": {\n    \"b\": [\n      \"1\",\n      \"2\"\n    ]\n  }\n}"
    );
}

#[test]
fn the_extension_parameters() {
    let mut p = Params::for_method(Method::Json);
    p.set_extension("json-nodes", "direct").unwrap();
    p.set_extension("json-arrays", "sense, tei:form  x")
        .unwrap();
    assert_eq!(p.json_nodes, JsonNodes::Direct);
    assert_eq!(p.json_arrays, ["sense", "tei:form", "x"]);
    p.set_extension("json-nodes", " w3c ").unwrap();
    assert_eq!(p.json_nodes, JsonNodes::W3c);
    let err = |name, value| {
        Params::default()
            .set_extension(name, value)
            .unwrap_err()
            .code()
    };
    assert_eq!(err("json-nodes", "xml"), "SEPM0016");
    assert_eq!(err("indent", "yes"), "SEPM0017");
    // Without the extension, nodes are XML in a string, as Serialization
    // 3.1 says.
    let w3c = serialize(
        &Sequence::one(root("<a>1</a>")),
        &Params::for_method(Method::Json),
    );
    assert_eq!(w3c.unwrap(), r#""<a>1<\/a>""#);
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

/// Every string in `v`, keys included.
fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|m| strings(m, out)),
        Value::Object(o) => {
            for (k, m) in o {
                out.push(k.clone());
                strings(m, out);
            }
        }
        _ => {}
    }
}

/// Checks that every `#text` equals the string value its `#content`
/// parts spell out.
fn check_mixed(v: &Value) {
    match v {
        Value::Array(a) => a.iter().for_each(check_mixed),
        Value::Object(o) => {
            if let (Some(Value::String(text)), Some(Value::Array(parts))) =
                (o.get("#text"), o.get("#content"))
            {
                assert_eq!(*text, parts.iter().map(spelled).collect::<String>());
            }
            o.values().for_each(check_mixed);
        }
        _ => {}
    }
}

/// The text a mapped value spells out, as the element's string value.
fn spelled(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(spelled).collect(),
        Value::Object(o) => match (o.get("#text"), o.get("#content")) {
            (_, Some(parts)) => spelled(parts),
            (Some(text), None) => spelled(text),
            _ => o
                .iter()
                .filter(|(k, _)| !k.starts_with('@'))
                .map(|(_, m)| spelled(m))
                .collect(),
        },
        _ => String::new(),
    }
}

#[test]
fn fixtures_map_without_xml_strings() {
    for path in fixtures() {
        let bytes = std::fs::read(&path).unwrap();
        let d = parse_tree(&bytes, ParseOptions::default())
            .unwrap()
            .root_handle();
        let v = direct(Sequence::one(d), &[]);
        let mut all = Vec::new();
        strings(&v, &mut all);
        assert!(all.len() > 100, "{}", path.display());
        for s in &all {
            assert!(!s.contains("</"), "{}: an XML string: {s}", path.display());
        }
        check_mixed(&v);
    }
}

#[test]
fn dictionary_entries_read_by_name() {
    let path = fixtures()
        .into_iter()
        .find(|p| p.ends_with("haller1_0001-0017.xml"))
        .unwrap();
    let d = parse_tree(&std::fs::read(path).unwrap(), ParseOptions::default())
        .unwrap()
        .root_handle();
    let v = direct(Sequence::one(d), &["subEntry"]);
    let entry = &v["TEI"]["text"]["body"]["entry"][0];
    assert_eq!(entry["@num"], "1");
    assert_eq!(entry["num"], "1.");
    let sub = &entry["subEntry"][0];
    assert_eq!(sub["@page"], "1");
    assert_eq!(sub["division"]["form"][0]["lemma"][0], "VESMÍR");
    let lemma = &sub["division"]["form"][0]["lemma"][1];
    assert_eq!(lemma["#text"], "zř. všehomír");
    assert_eq!(lemma["#content"][0], json!({"usg": "zř."}));
}
