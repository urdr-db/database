//! Serialization tests: the XML and JSON methods, canonical XML and the
//! round trip of the fixtures (P1-01 and P1-04 acceptance).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::PathBuf;

use urdr_xdm::{AtomicValue, Item, NodeHandle, Sequence, XdmArray, XdmMap};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, canonical, serialize, serialize_to_bytes};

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
        "<?pi d?><a xmlns=\"u\" xmlns:p=\"v\" p:x=\"&lt;&#34;\"><b xmlns=\"\">1 &amp; 2</b><c/><!--k--></a>"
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
    // A lone attribute is an error, unless the Urdr extension writes it
    // as its value.
    let attr = entry.attributes().next().unwrap();
    assert_eq!(json(&Sequence::one(attr.clone())), Err("SENR0001"));
    let values = Params {
        json_attribute_values: true,
        ..Params::for_method(Method::Json)
    };
    assert_eq!(serialize(&Sequence::one(attr), &values).unwrap(), r#""1""#);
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

/// Parameters from `declare option`-style name and value pairs.
fn params(pairs: &[(&str, &str)]) -> Params {
    let mut p = Params::default();
    let resolve = |prefix: &str| (prefix == "p").then(|| "urn:p".to_owned());
    for (name, value) in pairs {
        p.set(name, value, &resolve).unwrap();
    }
    p
}

fn with(seq: &Sequence, pairs: &[(&str, &str)]) -> Result<String, &'static str> {
    serialize(seq, &params(pairs)).map_err(|e| e.code())
}

#[test]
fn parameters_by_name() {
    let p = params(&[
        ("indent", " yes "),
        ("standalone", "omit"),
        ("method", "Q{}html"),
    ]);
    assert!(p.indent);
    assert_eq!(p.method, Method::Html);
    let mut p = Params::default();
    let none = |_: &str| None;
    assert_eq!(
        p.set("indent", "maybe", &none).unwrap_err().code(),
        "SEPM0016"
    );
    assert_eq!(
        p.set("colour", "red", &none).unwrap_err().code(),
        "SEPM0017"
    );
    assert_eq!(
        p.set("encoding", "no-such-encoding", &none)
            .unwrap_err()
            .code(),
        "SESU0007"
    );
    assert_eq!(
        p.set("cdata-section-elements", "q:a", &none)
            .unwrap_err()
            .code(),
        "SEPM0016"
    );
}

#[test]
fn xml_parameters() {
    let d = doc("<a><b>x</b><c>1 ]]&gt; 2</c></a>");
    let one = Sequence::one(d.clone());
    assert_eq!(
        with(
            &one,
            &[("omit-xml-declaration", "no"), ("standalone", "yes")]
        )
        .unwrap(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><a><b>x</b><c>1 ]]&gt; 2</c></a>"
    );
    assert_eq!(
        with(
            &one,
            &[("omit-xml-declaration", "yes"), ("standalone", "yes")]
        ),
        Err("SEPM0009")
    );
    assert_eq!(
        with(&one, &[("omit-xml-declaration", "yes"), ("indent", "yes")]).unwrap(),
        "<a>\n  <b>x</b>\n  <c>1 ]]&gt; 2</c>\n</a>"
    );
    assert_eq!(
        with(
            &one,
            &[
                ("omit-xml-declaration", "yes"),
                ("cdata-section-elements", "c")
            ]
        )
        .unwrap(),
        "<a><b>x</b><c><![CDATA[1 ]]]]><![CDATA[> 2]]></c></a>"
    );
    assert_eq!(
        with(
            &one,
            &[("omit-xml-declaration", "yes"), ("doctype-system", "a.dtd")]
        )
        .unwrap(),
        "<!DOCTYPE a SYSTEM \"a.dtd\">\n<a><b>x</b><c>1 ]]&gt; 2</c></a>"
    );
    let text = Sequence::one(AtomicValue::string("é\u{85}"));
    assert_eq!(
        with(
            &text,
            &[("omit-xml-declaration", "yes"), ("encoding", "US-ASCII")]
        )
        .unwrap(),
        "&#xE9;&#x85;"
    );
    let three = Sequence::from(vec![
        Item::from(AtomicValue::integer(1)),
        Item::from(AtomicValue::integer(2)),
        Item::Node(d),
    ]);
    assert_eq!(
        with(
            &three,
            &[("omit-xml-declaration", "yes"), ("item-separator", "|")]
        )
        .unwrap(),
        "1|2|<a><b>x</b><c>1 ]]&gt; 2</c></a>"
    );
}

#[test]
fn character_maps_and_normalization() {
    let mut p = params(&[
        ("omit-xml-declaration", "yes"),
        ("normalization-form", "NFC"),
    ]);
    p.character_maps.insert('<', "<!-- lt -->".to_owned());
    let seq = Sequence::one(doc("<a x='c&#807;'>&lt;c&#807;</a>"));
    assert_eq!(
        serialize(&seq, &p).unwrap(),
        "<a x=\"\u{e7}\"><!-- lt -->\u{e7}</a>"
    );
}

#[test]
fn html_and_xhtml() {
    let page = Sequence::one(doc(
        "<html><head><title>T</title></head><body><p>a<br/>b</p><option selected='selected'/><script>if (a &lt; b) x()</script></body></html>",
    ));
    assert_eq!(
        with(&page, &[("method", "html")]).unwrap(),
        "<!DOCTYPE html>\n<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\"><title>T</title></head><body><p>a<br>b</p><option selected></option><script>if (a < b) x()</script></body></html>"
    );
    assert_eq!(
        with(
            &page,
            &[
                ("method", "xhtml"),
                ("omit-xml-declaration", "yes"),
                ("include-content-type", "no")
            ]
        )
        .unwrap(),
        "<!DOCTYPE html>\n<html><head><title>T</title></head><body><p>a<br />b</p><option selected=\"selected\"></option><script>if (a &lt; b) x()</script></body></html>"
    );
    let link = Sequence::one(doc("<a href='b c/\u{e9}.html'>x</a>"));
    assert_eq!(
        with(&link, &[("method", "html")]).unwrap(),
        "<a href=\"b c/%C3%A9.html\">x</a>"
    );
    // HTML5 takes the C1 controls only as character references.
    let control = Sequence::one(doc("<p title='&#x85;'>&#x9f;</p>"));
    assert_eq!(
        with(&control, &[("method", "html")]).unwrap(),
        "<p title=\"&#x85;\">&#x9F;</p>"
    );
    // The value is escaped in NFC: a decomposed é gives the same URI.
    let decomposed = Sequence::one(doc("<a href='b c/e\u{301}.html'>x</a>"));
    assert_eq!(
        with(&decomposed, &[("method", "html")]).unwrap(),
        "<a href=\"b c/%C3%A9.html\">x</a>"
    );
}

#[test]
fn html_output_details() {
    // Character maps leave an escaped URI attribute alone; a quote is
    // written as a character reference.
    let mut p = params(&[("method", "html")]);
    p.character_maps.insert('z', "[Z]".to_owned());
    let link = Sequence::one(doc("<a href='z.html' title='\"z\"'>z</a>"));
    assert_eq!(
        serialize(&link, &p).unwrap(),
        "<a href=\"z.html\" title=\"&#34;[Z]&#34;\">[Z]</a>"
    );
    // No HTML5 DOCTYPE before an `html` in another namespace.
    let alien = Sequence::one(doc("<html xmlns='urn:x'><head/></html>"));
    assert_eq!(
        with(
            &alien,
            &[
                ("method", "xhtml"),
                ("html-version", "5.0"),
                ("omit-xml-declaration", "yes")
            ]
        )
        .unwrap(),
        "<html xmlns=\"urn:x\"><head></head></html>"
    );
    // An SVG prefix that an attribute uses stays declared.
    let svg = Sequence::one(doc(
        "<html><svg xmlns='http://www.w3.org/2000/svg' xmlns:s='http://www.w3.org/2000/svg'><g s:a='1'/></svg></html>",
    ));
    assert_eq!(
        with(&svg, &[("method", "html"), ("include-content-type", "no")]).unwrap(),
        "<!DOCTYPE html>\n<html><svg xmlns=\"http://www.w3.org/2000/svg\"><g xmlns:s=\"http://www.w3.org/2000/svg\" s:a=\"1\"/></svg></html>"
    );
    // `>` cannot end up in an HTML processing instruction.
    let pi = Sequence::one(doc("<html><?p a>b?></html>"));
    assert_eq!(with(&pi, &[("method", "html")]), Err("SERE0015"));
}

#[test]
fn unsupported_versions() {
    // Serialization 3.1 defines the HTML method for versions 1.0 to
    // 5.0 and the XML method for 1.0 and 1.1; a serializer that does
    // not support the version asked for raises SESU0013.
    let page = Sequence::one(doc("<html><body><p>x</p></body></html>"));
    for (parameters, supported) in [
        (&[("method", "html"), ("version", "4.01")][..], true),
        (&[("method", "html"), ("version", "5.0")], true),
        (&[("method", "html"), ("html-version", " 5 ")], true),
        (&[("method", "html"), ("version", "1.0")], true),
        (&[("method", "html"), ("version", "0.0")], false),
        (&[("method", "html"), ("version", "6.0")], false),
        (&[("method", "html"), ("html-version", "5.1")], false),
        // The requested HTML version is `html-version` when both are given.
        (
            &[
                ("method", "html"),
                ("version", "9.0"),
                ("html-version", "5.0"),
            ],
            true,
        ),
        // For XHTML `version` is the XML version.
        (&[("method", "xhtml"), ("html-version", "5.0")], true),
        (&[("method", "xhtml"), ("html-version", "7.0")], false),
        (&[("method", "xhtml"), ("version", "1.0")], true),
        (&[("method", "xhtml"), ("version", "5.0")], false),
        (&[("method", "xml"), ("version", "1.1")], true),
        (&[("method", "xml"), ("version", "2.0")], false),
    ] {
        let result = with(&page, parameters).map(|_| ());
        let expected = if supported { Ok(()) } else { Err("SESU0013") };
        assert_eq!(result, expected, "{parameters:?}");
    }
}

#[test]
fn serialization_errors() {
    let mut p = Params::default();
    let resolve = |_: &str| None;
    assert_eq!(
        p.set("doctype-public", "\u{a3}[~]", &resolve)
            .map_err(|e| e.code()),
        Err("SEPM0016")
    );
    let combining = Sequence::one(doc("<a>\u{301}b</a>"));
    assert_eq!(
        with(&combining, &[("normalization-form", "fully-normalized")]),
        Err("SERE0012")
    );
    let cdata = Sequence::one(doc("<a>c\u{327}</a>"));
    assert_eq!(
        with(
            &cdata,
            &[
                ("normalization-form", "NFC"),
                ("cdata-section-elements", "a"),
                ("omit-xml-declaration", "yes")
            ]
        )
        .unwrap(),
        "<a><![CDATA[\u{e7}]]></a>"
    );
    // A C0 control, from an XML 1.1 document, has no form in XML 1.0.
    let bell = parse_tree(
        b"<?xml version='1.1'?><a b='&#1;'>&#7;</a>",
        ParseOptions {
            xml11: true,
            ..ParseOptions::default()
        },
    )
    .unwrap()
    .root_handle();
    let bell = Sequence::one(bell);
    assert_eq!(with(&bell, &[]), Err("SERE0006"));
    assert_eq!(
        with(
            &bell,
            &[("version", "1.1"), ("omit-xml-declaration", "yes")]
        )
        .unwrap(),
        "<a b=\"&#x1;\">&#x7;</a>"
    );
}

#[test]
fn text_method() {
    let seq = Sequence::from(vec![
        Item::Node(doc("<a>x &amp; <b>y</b><!--c--></a>")),
        Item::from(AtomicValue::string("<z>")),
    ]);
    assert_eq!(with(&seq, &[("method", "text")]).unwrap(), "x & y<z>");
    assert_eq!(
        with(
            &Sequence::one(AtomicValue::string("é")),
            &[("method", "text"), ("encoding", "US-ASCII")]
        ),
        Err("SERE0008")
    );
}

#[test]
fn json_parameters() {
    let mut map = XdmMap::new();
    map.insert(
        AtomicValue::string("a"),
        Sequence::one(AtomicValue::string("é")),
    );
    let mut array = XdmArray::new();
    array.push(Sequence::one(AtomicValue::integer(1)));
    map.insert(AtomicValue::string("b"), Sequence::one(array));
    let seq = Sequence::one(map);
    assert_eq!(
        with(&seq, &[("method", "json"), ("indent", "yes")]).unwrap(),
        "{\n  \"a\": \"é\",\n  \"b\": [\n    1\n  ]\n}"
    );
    assert_eq!(
        with(&seq, &[("method", "json"), ("encoding", "us-ascii")]).unwrap(),
        "{\"a\":\"\\u00E9\",\"b\":[1]}"
    );
    let node = Sequence::one(doc("<e>hi</e>"));
    assert_eq!(
        with(
            &node,
            &[("method", "json"), ("json-node-output-method", "text")]
        )
        .unwrap(),
        "\"hi\""
    );
}

#[test]
fn adaptive_method() {
    let mut map = XdmMap::new();
    map.insert(
        AtomicValue::integer(1),
        Sequence::from(vec![
            Item::from(AtomicValue::boolean(true)),
            Item::from(AtomicValue::double(1.5)),
        ]),
    );
    let attr = doc("<a x='1&lt;'/>")
        .children()
        .next()
        .unwrap()
        .attributes()
        .next()
        .unwrap();
    let seq = Sequence::from(vec![
        Item::from(AtomicValue::string("say \"hi\"")),
        Item::Map(map),
        Item::Node(attr),
        Item::from(AtomicValue::double(f64::NEG_INFINITY)),
    ]);
    assert_eq!(
        with(&seq, &[("method", "adaptive")]).unwrap(),
        "\"say \"\"hi\"\"\"\nmap{1:(true(),1.5e0)}\nx=\"1&lt;\"\n-INF"
    );
}

#[test]
fn adaptive_method_writes_what_its_encoding_lacks_as_a_reference() {
    // Serialization 3.1, section 10: what happens when a value would
    // cause a serialization error is implementation-defined. Urdr writes
    // the character reference wherever the character stands.
    let source = doc("<a><!--\u{aa} --><?p \u{aa}?><b>\u{aa}</b></a>");
    let nodes: Vec<Item> = source
        .children()
        .next()
        .unwrap()
        .children()
        .map(Item::Node)
        .collect();
    let mut items = vec![Item::from(AtomicValue::string("\u{aa}"))];
    items.extend(nodes);
    let seq = Sequence::from(items);
    let ascii = [
        ("method", "adaptive"),
        ("encoding", "us-ascii"),
        ("omit-xml-declaration", "yes"),
    ];
    assert_eq!(
        with(&seq, &ascii).unwrap(),
        "\"&#xAA;\"\n<!--&#xAA; -->\n<?p &#xAA;?>\n<b>&#xAA;</b>"
    );
    // The XML and text methods still refuse.
    for method in ["xml", "text"] {
        let err = with(&seq, &[("method", method), ("encoding", "us-ascii")]).unwrap_err();
        assert_eq!(err, "SERE0008", "{method}");
    }
    // An encoding that has the character writes it.
    assert_eq!(
        with(
            &Sequence::one(AtomicValue::string("\u{aa}")),
            &[("method", "adaptive")]
        )
        .unwrap(),
        "\"\u{aa}\""
    );
}

#[test]
fn encoded_output() {
    let seq = Sequence::one(AtomicValue::string("é"));
    let latin = params(&[("method", "text"), ("encoding", "ISO-8859-1")]);
    assert_eq!(serialize_to_bytes(&seq, &latin).unwrap(), vec![0xE9]);
    let bom = params(&[("method", "text"), ("byte-order-mark", "yes")]);
    assert_eq!(
        serialize_to_bytes(&seq, &bom).unwrap(),
        vec![0xEF, 0xBB, 0xBF, 0xC3, 0xA9]
    );
    let utf16 = params(&[("method", "text"), ("encoding", "UTF-16")]);
    assert_eq!(
        serialize_to_bytes(&seq, &utf16).unwrap(),
        vec![0xFE, 0xFF, 0x00, 0xE9]
    );
}

#[test]
fn parameter_document() {
    let d = doc(
        "<output:serialization-parameters xmlns:output='http://www.w3.org/2010/xslt-xquery-serialization'>\
           <output:method value='xml'/><output:omit-xml-declaration value='yes'/>\
           <output:use-character-maps><output:character-map character='a' map-string='AAA'/></output:use-character-maps>\
         </output:serialization-parameters>",
    );
    let mut p = Params::default();
    p.apply_document(&d).unwrap();
    assert_eq!(
        serialize(&Sequence::one(doc("<x>abc</x>")), &p).unwrap(),
        "<x>AAAbc</x>"
    );
    let bad = doc(
        "<output:serialization-parameters xmlns:output='http://www.w3.org/2010/xslt-xquery-serialization'>\
           <output:indent value='maybe'/></output:serialization-parameters>",
    );
    assert_eq!(
        Params::default().apply_document(&bad).unwrap_err().code(),
        "SEPM0017"
    );
}

#[test]
fn unprefixed_names_in_a_parameter_document_use_the_default_namespace() {
    let d = doc(
        "<output:serialization-parameters xmlns:output='http://www.w3.org/2010/xslt-xquery-serialization'>\
           <output:omit-xml-declaration value='yes'/>\
           <output:cdata-section-elements xmlns='urn:d' value='e'/>\
         </output:serialization-parameters>",
    );
    let mut p = Params::default();
    p.apply_document(&d).unwrap();
    assert_eq!(
        serialize(
            &Sequence::one(doc("<r><e xmlns='urn:d'>x</e><e>y</e></r>")),
            &p
        )
        .unwrap(),
        "<r><e xmlns=\"urn:d\"><![CDATA[x]]></e><e>y</e></r>"
    );
}

#[test]
fn doctype_and_standalone_need_one_element() {
    let two = Sequence::from(vec![
        Item::Node(doc("<a/>").children().next().unwrap()),
        Item::Node(doc("<b/>").children().next().unwrap()),
    ]);
    let standalone = Params {
        standalone: Some(true),
        ..Params::default()
    };
    assert_eq!(serialize(&two, &standalone).unwrap_err().code(), "SEPM0004");
    let doctype = Params {
        doctype_system: Some("urn:x".into()),
        ..Params::default()
    };
    assert_eq!(serialize(&two, &doctype).unwrap_err().code(), "SEPM0004");
    let text = Sequence::from(vec![
        Item::Node(doc("<a/>").children().next().unwrap()),
        Item::Atomic(AtomicValue::string("t")),
    ]);
    assert_eq!(serialize(&text, &doctype).unwrap_err().code(), "SEPM0004");
    let one = Sequence::one(doc("<!--c--><a/>"));
    assert!(
        serialize(&one, &standalone)
            .unwrap()
            .ends_with("<!--c--><a/>")
    );
}

#[test]
fn text_with_escaping_disabled_is_written_as_it_is() {
    let mut b = urdr_xml_parse::TreeBuilder::new();
    b.start_element(urdr_xdm::QName::new(None, None, "a"), Vec::new())
        .unwrap();
    b.text("<");
    b.text_unescaped("<b/>&nbsp;").unwrap();
    b.end().unwrap();
    let tree = b.finish().unwrap();
    let seq = Sequence::one(tree.root_handle());
    assert_eq!(xml(&seq), "<a>&lt;<b/>&nbsp;</a>");
    assert_eq!(
        with(
            &seq,
            &[
                ("cdata-section-elements", "a"),
                ("omit-xml-declaration", "yes")
            ]
        )
        .unwrap(),
        "<a><![CDATA[<]]><b/>&nbsp;</a>"
    );
}

#[test]
fn elements_declare_only_the_namespaces_their_parent_lacks() {
    // An element with no declarations of its own, written with the
    // binding of its parent, has the parent's scope; every other one
    // declares what it needs and undeclares what it must.
    for source in [
        r#"<a xmlns="u"><b><c/></b><b xmlns="v"><c/><d xmlns="u"><e/></d></b><p:f xmlns:p="w"><p:g/><h/><i xmlns=""><j/></i></p:f></a>"#,
        r#"<p:a xmlns:p="u" xmlns:q="v"><p:b q:x="1"><q:c><q:d/><p:e/></q:c></p:b><f><g/></f></p:a>"#,
        r#"<a><b xmlns="u"><c/></b><d><e xmlns:p="v" p:x="1"><f/></e></d></a>"#,
    ] {
        assert_eq!(xml(&Sequence::one(doc(source))), source);
    }
    // An element written on its own declares what its ancestors did, and
    // the elements inside it nothing more.
    let d = doc(r#"<a xmlns="u" xmlns:p="w"><b><c><p:d/></c><c/></b></a>"#);
    let b = d.children().next().unwrap().children().next().unwrap();
    assert_eq!(
        xml(&Sequence::one(b)),
        r#"<b xmlns="u" xmlns:p="w"><c><p:d/></c><c/></b>"#
    );
    // HTML5 writes SVG names without their prefix, and declares the
    // prefix only on an element with an attribute that uses it: such a
    // scope is not passed on to the elements inside.
    let page = Sequence::one(doc(concat!(
        r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:s="http://www.w3.org/2000/svg">"#,
        r#"<body><s:svg><s:g s:x="1"><s:a/><s:a s:y="2"/></s:g><s:g><s:a/></s:g></s:svg><p><b/></p></body></html>"#
    )));
    assert_eq!(
        with(
            &page,
            &[
                ("method", "html"),
                ("version", "5.0"),
                ("include-content-type", "no")
            ]
        )
        .unwrap(),
        "<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><svg xmlns=\"http://www.w3.org/2000/svg\"><g xmlns:s=\"http://www.w3.org/2000/svg\" s:x=\"1\"><a/><a s:y=\"2\"/></g><g><a/></g></svg><p><b></b></p></body></html>"
    );
    assert_eq!(
        with(
            &page,
            &[
                ("method", "xhtml"),
                ("html-version", "5.0"),
                ("omit-xml-declaration", "yes"),
                ("include-content-type", "no")
            ]
        )
        .unwrap(),
        "<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><svg xmlns=\"http://www.w3.org/2000/svg\"><g xmlns:s=\"http://www.w3.org/2000/svg\" s:x=\"1\"><a></a><a s:y=\"2\"></a></g><g><a></a></g></svg><p><b></b></p></body></html>"
    );
    assert_eq!(
        with(
            &page,
            &[
                ("method", "xml"),
                ("omit-xml-declaration", "yes"),
                ("indent", "yes")
            ]
        )
        .unwrap(),
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:s=\"http://www.w3.org/2000/svg\">\n  <body>\n    <s:svg>\n      <s:g s:x=\"1\">\n        <s:a/>\n        <s:a s:y=\"2\"/>\n      </s:g>\n      <s:g>\n        <s:a/>\n      </s:g>\n    </s:svg>\n    <p>\n      <b/>\n    </p>\n  </body>\n</html>"
    );
}

#[test]
fn text_is_escaped_between_runs_of_plain_characters() {
    let d = Sequence::one(doc(concat!(
        "<a x='p&amp;q&lt;r&gt;s&quot;t&#9;u&#10;v&#13;w \u{e9}&amp;{z}'>",
        "plain &amp;&amp; &lt;x&gt; \"q\" tab\there&#13;\u{e9}&#x85;\u{2028}end&amp;</a>"
    )));
    assert_eq!(
        xml(&d),
        "<a x=\"p&amp;q&lt;r&gt;s&#34;t&#x9;u&#xA;v&#xD;w é&amp;{z}\">plain &amp;&amp; &lt;x&gt; \"q\" tab\there&#xD;é&#x85;&#x2028;end&amp;</a>"
    );
    assert_eq!(
        with(
            &d,
            &[("omit-xml-declaration", "yes"), ("encoding", "US-ASCII")]
        )
        .unwrap(),
        "<a x=\"p&amp;q&lt;r&gt;s&#34;t&#x9;u&#xA;v&#xD;w &#xE9;&amp;{z}\">plain &amp;&amp; &lt;x&gt; \"q\" tab\there&#xD;&#xE9;&#x85;&#x2028;end&amp;</a>"
    );
    assert_eq!(
        with(&d, &[("method", "html"), ("encoding", "ISO-8859-1")]).unwrap(),
        "<a x=\"p&amp;q<r>s&#34;t\tu&#xA;v&#xD;w é&{z}\">plain &amp;&amp; &lt;x&gt; \"q\" tab\there&#xD;é&#x85;&#x2028;end&amp;</a>"
    );
    assert_eq!(
        with(&d, &[("method", "text")]).unwrap(),
        "plain && <x> \"q\" tab\there\ré\u{85}\u{2028}end&"
    );
    assert_eq!(
        with(&d, &[("method", "text"), ("encoding", "US-ASCII")]),
        Err("SERE0008")
    );
    // Characters past ASCII are written as they are where the encoding
    // holds them, whatever the first byte of their UTF-8 form.
    let wide = "\u{2013}\u{a0}\u{1F600}\u{e9}\u{3b1}";
    let d = Sequence::one(doc(&format!("<a x='{wide}'>{wide}\n\t{wide}</a>")));
    assert_eq!(xml(&d), format!("<a x=\"{wide}\">{wide}\n\t{wide}</a>"));
    let references = "&#x2013;&#xA0;&#x1F600;&#xE9;&#x3B1;";
    assert_eq!(
        with(
            &d,
            &[("omit-xml-declaration", "yes"), ("encoding", "US-ASCII")]
        )
        .unwrap(),
        format!("<a x=\"{references}\">{references}\n\t{references}</a>")
    );
    // A name the encoding lacks is an error; ASCII names are written in
    // every encoding.
    let named = Sequence::one(doc("<\u{e9} a='1'><b/></\u{e9}>"));
    assert_eq!(
        with(
            &named,
            &[("omit-xml-declaration", "yes"), ("encoding", "US-ASCII")]
        ),
        Err("SERE0008")
    );
    assert_eq!(
        with(
            &named,
            &[("omit-xml-declaration", "yes"), ("encoding", "ISO-8859-1")]
        )
        .unwrap(),
        "<é a=\"1\"><b/></é>"
    );
}

#[test]
fn a_character_to_escape_is_found_at_every_place_of_a_text() {
    // The writer looks for the first character it cannot write as it is
    // four bytes at a time, then within the four.
    for len in 1..13 {
        for at in 0..len {
            for (source, written, ascii) in [
                ("&amp;", "&amp;", "&amp;"),
                ("&lt;", "&lt;", "&lt;"),
                ("&#x85;", "&#x85;", "&#x85;"),
                ("\u{e9}", "\u{e9}", "&#xE9;"),
            ] {
                let (before, after) = ("a".repeat(at), "b".repeat(len - at - 1));
                let d = Sequence::one(doc(&format!(
                    "<e x='{before}{source}{after}'>{before}{source}{after}</e>"
                )));
                assert_eq!(
                    xml(&d),
                    format!("<e x=\"{before}{written}{after}\">{before}{written}{after}</e>")
                );
                assert_eq!(
                    with(
                        &d,
                        &[("omit-xml-declaration", "yes"), ("encoding", "US-ASCII")]
                    )
                    .unwrap(),
                    format!("<e x=\"{before}{ascii}{after}\">{before}{ascii}{after}</e>")
                );
            }
        }
    }
}

#[test]
fn html_knows_its_elements_and_attributes_in_any_case() {
    let page = Sequence::one(doc(concat!(
        "<HTML><Body><P>a<BR/>b</P><INPUT CHECKED='checked'/><A HREF='b/\u{e9}'>x</A>",
        "<SCRIPT>a &lt; b</SCRIPT><Style>p &gt; b</Style><PRE> <B>x</B> </PRE></Body></HTML>"
    )));
    assert_eq!(
        with(&page, &[("method", "html"), ("indent", "yes")]).unwrap(),
        // `INPUT` and `A` are inline, so nothing is indented beside them.
        concat!(
            "<!DOCTYPE html>\n<HTML>\n  <Body><P>a<BR>b</P><INPUT CHECKED><A HREF=\"b/%C3%A9\">x</A>",
            "<SCRIPT>a < b</SCRIPT><Style>p > b</Style><PRE> <B>x</B> </PRE></Body>\n</HTML>"
        )
    );
    // Without them the block elements are indented, but not what is in
    // `PRE`.
    let page = Sequence::one(doc(
        "<HTML><Body><DIV><P>a</P></DIV><PRE><DIV><P>b</P></DIV></PRE></Body></HTML>",
    ));
    assert_eq!(
        with(&page, &[("method", "html"), ("indent", "yes")]).unwrap(),
        concat!(
            "<!DOCTYPE html>\n<HTML>\n  <Body>\n    <DIV>\n      <P>a</P>\n    </DIV>\n",
            "    <PRE><DIV><P>b</P></DIV></PRE>\n  </Body>\n</HTML>"
        )
    );
}
