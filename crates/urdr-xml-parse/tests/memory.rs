//! `Parser::from_bytes` reads a document held in memory and gives what
//! `Parser::new` gives for the same bytes: the same events, positions,
//! declarations and errors.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::{Path, PathBuf};

use urdr_xml_parse::{Event, FileResolver, ParseOptions, Parser, XmlError};

/// Everything a caller can see of a parse: each event with the position
/// after it, then the document type as read, or the error.
type Seen = (Vec<(Event, u64)>, String, Option<XmlError>);

fn drain(parser: Result<Parser<'_>, XmlError>) -> Seen {
    let mut parser = match parser {
        Ok(p) => p,
        Err(e) => return (Vec::new(), String::new(), Some(e)),
    };
    let mut events = Vec::new();
    let error = loop {
        match parser.next_event() {
            Ok(Some(e)) => events.push((e, parser.position())),
            Ok(None) => break None,
            Err(e) => break Some(e),
        }
    };
    let doctype = format!(
        "{:?} {:?}",
        parser.document_type(),
        parser.unparsed_entities()
    );
    (events, doctype, error)
}

/// Asserts that both ways of reading `doc` agree, and returns what they
/// saw.
fn same(doc: &[u8], options: ParseOptions<'_>, what: &str) -> Seen {
    let stream = drain(Parser::new(doc, options));
    let memory = drain(Parser::from_bytes(doc, options));
    assert_eq!(stream.2, memory.2, "error of {what}");
    assert_eq!(stream.1, memory.1, "document type of {what}");
    assert_eq!(stream.0.len(), memory.0.len(), "events of {what}");
    for (a, b) in stream.0.iter().zip(&memory.0) {
        assert_eq!(a, b, "in {what}");
    }
    memory
}

fn xml11() -> ParseOptions<'static> {
    ParseOptions {
        xml11: true,
        ..ParseOptions::default()
    }
}

const DOCUMENT: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>\r\n\
<!-- před kořenem -->\r\n\
<?pi  some data ?>\n\
<!DOCTYPE r [\n\
  <!ELEMENT r ANY>\n\
  <!ATTLIST r kind (a|b) 'a' id ID #IMPLIED>\n\
  <!ENTITY who \"svět &amp; <b>já</b>\">\n\
  <!ENTITY plain 'jen text'>\n\
  <!NOTATION gif SYSTEM 'image/gif'>\n\
  <!ENTITY pic SYSTEM 'pic.gif' NDATA gif>\n\
]>\n\
<r xmlns='urn:a' xmlns:p=\"urn:p\" id = 'x1' p:at=\"a&lt;b &#x10D; &plain;\tc\r\nd\">\n\
  text ]] > with žluťoučký kůň &amp; &#169; &who;\r\n\
  <p:e xml:space='preserve'>  <![CDATA[ <raw> & ]] ]]>]]&gt; </p:e>\n\
  <empty/><empty a='1'\n     b = \"2\" />\n\
  <!-- a comment - with dashes -->\n\
  <?target?><?target data?>\n\
  <deep><deep><deep xmlns=''>𝄞</deep></deep></deep>\n\
</r>\n\
<!-- after --><?end?>\n";

#[test]
fn a_document_with_every_construct() {
    let (events, doctype, error) = same(DOCUMENT.as_bytes(), ParseOptions::default(), "it");
    assert_eq!(error, None);
    assert!(doctype.contains("pic"), "{doctype}");
    assert!(events.len() > 30);
    let plain = ParseOptions {
        namespaces: false,
        ..ParseOptions::default()
    };
    assert_eq!(
        same(DOCUMENT.as_bytes(), plain, "it, without namespaces").2,
        None
    );
}

#[test]
fn every_start_of_a_document() {
    // A document cut anywhere ends in the same events and the same error.
    let bytes = DOCUMENT.as_bytes();
    for end in 0..bytes.len() {
        same(
            &bytes[..end],
            ParseOptions::default(),
            &format!("the first {end} bytes"),
        );
    }
}

#[test]
fn documents_that_are_not_well_formed() {
    for doc in [
        "",
        "   ",
        "text",
        "<a>",
        "<a></b>",
        "<a/><b/>",
        "<a/>text",
        "</a>",
        "<a b='1' b='2'/>",
        "<a b=1/>",
        "<a b='<'/>",
        "<a>&undefined;</a>",
        "<a>&#0;</a>",
        "<a>]]></a>",
        "<a><!-- a -- b --></a>",
        "<a><![CDATA[open</a>",
        "<a><?xml version='1.0'?></a>",
        " <?xml version='1.0'?><a/>",
        "<?xml version='1.0' encoding='x-unknown'?><a/>",
        "<?xml version='1.0' encoding='UTF-16'?><a/>",
        "<?xml version='1.0' encoding='ISO-8859-1'?><a>é</a>",
        "<a xmlns:p=''><p:b/></a>",
        "<p:a/>",
        "<a:b:c/>",
        "<!DOCTYPE a [<!ENTITY e '&e;'>]><a>&e;</a>",
        "<!DOCTYPE a><!DOCTYPE a><a/>",
        "<a/><!DOCTYPE a>",
        "<a>\u{1}</a>",
        "<a>\u{fffe}</a>",
        "<a b='\u{b}'/>",
    ] {
        same(doc.as_bytes(), ParseOptions::default(), doc);
        same(doc.as_bytes(), xml11(), doc);
    }
}

#[test]
fn bytes_that_are_not_utf8() {
    for doc in [
        &b"<a>\xFF</a>"[..],
        b"<a b='\xC3'/>",
        b"<a><!-- \xE2\x82 --></a>",
        b"<a\xC0\x80/>",
        b"<a>text</a\xFF>",
        b"<a><b/>\xED\xA0\x80</a>",
    ] {
        let (_, _, error) = same(doc, ParseOptions::default(), &format!("{doc:?}"));
        assert!(error.is_some(), "{doc:?}");
    }
}

#[test]
fn byte_order_marks() {
    let bom = "\u{feff}".as_bytes();
    let with = |n: usize, rest: &str| {
        let mut doc = bom.repeat(n);
        doc.extend_from_slice(rest.as_bytes());
        doc
    };
    let one = with(1, "<?xml version='1.0' encoding='utf-8'?><a>á<b/></a>");
    let (events, _, error) = same(&one, ParseOptions::default(), "one mark");
    assert_eq!(error, None);
    // The mark is not counted in positions.
    assert_eq!(events[0].1, 38);
    assert!(
        same(&with(2, "<a/>"), ParseOptions::default(), "two marks")
            .2
            .is_some()
    );
    assert!(
        same(&with(1, ""), ParseOptions::default(), "only a mark")
            .2
            .is_some()
    );
    let latin = with(1, "<?xml version='1.0' encoding='ISO-8859-1'?><a/>");
    assert!(
        same(&latin, ParseOptions::default(), "a mark and Latin-1")
            .2
            .is_some()
    );
}

#[test]
fn other_encodings_are_decoded_first() {
    let doc = "<?xml version='1.0' encoding='UTF-16'?><r a='ž'>žluť</r>";
    let mut utf16 = vec![0xFF, 0xFE];
    for u in doc.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    assert_eq!(same(&utf16, ParseOptions::default(), "UTF-16").2, None);
    let latin = b"<?xml version='1.0' encoding='ISO-8859-1'?><r>\xE9\x85</r>";
    let (events, _, error) = same(latin, ParseOptions::default(), "Latin-1");
    assert_eq!(error, None);
    assert!(
        events
            .iter()
            .any(|(e, _)| *e == Event::Text("\u{e9}\u{85}".into()))
    );
}

#[test]
fn xml11_line_ends() {
    let doc = "<?xml version='1.1'?><r a='x\u{85}y'\u{2028}>a\r\u{85}b\u{2028}c&#1;</r>";
    let (events, _, error) = same(doc.as_bytes(), xml11(), "XML 1.1");
    assert_eq!(error, None);
    assert!(
        events
            .iter()
            .any(|(e, _)| *e == Event::Text("a\nb\nc\u{1}".into()))
    );
    // Without the option the document is read as XML 1.0.
    same(
        doc.as_bytes(),
        ParseOptions::default(),
        "XML 1.1 read as 1.0",
    );
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|e| e == "xml") {
            out.push(path);
        }
    }
}

#[test]
fn the_fixtures() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures");
    let mut found = Vec::new();
    files(&dir, &mut found);
    assert!(!found.is_empty());
    for path in found {
        let bytes = std::fs::read(&path).unwrap();
        let what = path.display().to_string();
        assert_eq!(same(&bytes, ParseOptions::default(), &what).2, None);
    }
}

/// Every document of the W3C XML conformance suite, well-formed or not,
/// read with and without namespaces and with XML 1.1 on and off. The
/// suite is found as `tests/xmlconf.rs` finds it.
#[test]
fn the_documents_of_the_conformance_suite() {
    let dir = match std::env::var_os("URDR_XMLCONF_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xmlconf"),
    };
    if !dir.join("xmlconf.xml").is_file() {
        let required =
            std::env::var("URDR_REQUIRE_TESTDATA").is_ok_and(|v| v != "0" && !v.is_empty());
        assert!(
            !required,
            "XML conformance suite not found in {}",
            dir.display()
        );
        eprintln!(
            "SKIPPED: XML conformance suite not found in {}",
            dir.display()
        );
        return;
    }
    let mut found = Vec::new();
    files(&dir, &mut found);
    found.sort();
    assert!(found.len() > 2000, "{} documents", found.len());
    let resolver = FileResolver::new(&dir);
    for path in found {
        let bytes = std::fs::read(&path).unwrap();
        let relative = path
            .strip_prefix(&dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for (namespaces, xml11) in [(true, false), (false, false), (true, true)] {
            let options = ParseOptions {
                namespaces,
                xml11,
                resolver: Some(&resolver),
                base_uri: Some(&relative),
                ..ParseOptions::default()
            };
            same(&bytes, options, &relative);
        }
    }
}
