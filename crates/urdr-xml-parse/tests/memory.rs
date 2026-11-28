//! `Parser::from_bytes` reads a document held in memory and gives what
//! `Parser::new` gives for the same bytes: the same events, positions,
//! declarations and errors. `Parser::read` hands a `Handler` what
//! `Parser::next_event` returns, and the tree built that way is the tree
//! built from the events.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::{Path, PathBuf};

use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::{
    Event, FileResolver, Handler, NameRef, ParseOptions, Parser, StartTag, TreeBuilder, XmlError,
    parse_tree,
};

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

/// Keeps what a handler is given as events, the pieces of a text joined,
/// and where each entity was loaded from.
#[derive(Default)]
struct Recorder {
    events: Vec<Event>,
    locations: Vec<Option<String>>,
}

impl Handler for Recorder {
    fn start_element(&mut self, start: &StartTag<'_>) -> Result<(), XmlError> {
        self.events
            .push(Event::StartElement(start.to_start_element()));
        Ok(())
    }

    fn end_element(&mut self, name: &NameRef<'_>) -> Result<(), XmlError> {
        self.events.push(Event::EndElement(name.to_qname()));
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), XmlError> {
        match self.events.last_mut() {
            Some(Event::Text(before)) => before.push_str(text),
            _ => self.events.push(Event::Text(text.to_owned())),
        }
        Ok(())
    }

    fn event(&mut self, event: Event, location: Option<&str>) -> Result<(), XmlError> {
        if matches!(event, Event::StartEntity(_)) {
            self.locations.push(location.map(str::to_owned));
        }
        self.events.push(event);
        Ok(())
    }
}

/// What a handler is given of `doc`, and the error that ends it.
fn handled(doc: &[u8], options: ParseOptions<'_>) -> (Recorder, Option<XmlError>) {
    let mut recorder = Recorder::default();
    let mut parser = match Parser::from_bytes(doc, options) {
        Ok(p) => p,
        Err(e) => return (recorder, Some(e)),
    };
    let error = loop {
        match parser.read(&mut recorder) {
            Ok(true) => {}
            Ok(false) => break None,
            Err(e) => break Some(e),
        }
    };
    (recorder, error)
}

/// One line for each node of a tree: its kind, name, value, base URI
/// and, for an element, the namespaces in scope.
fn nodes(node: &NodeHandle, out: &mut Vec<String>) {
    let tree = node.tree();
    let value = match node.kind() {
        NodeKind::Document | NodeKind::Element => String::new(),
        _ => node.string_value(),
    };
    out.push(format!(
        "{:?} {:?} {value:?} {:?} {:?} {} {}",
        node.kind(),
        node.name(),
        tree.base_uri(node.key()),
        tree.in_scope_namespaces(node.key()),
        node.is_id(),
        node.is_idrefs(),
    ));
    for a in node.attributes() {
        nodes(&a, out);
    }
    for c in node.children() {
        nodes(&c, out);
    }
}

/// The tree of `doc` built from the events of [`Parser::next_event`].
fn tree_of_events(doc: &[u8], options: ParseOptions<'_>) -> Result<Vec<String>, XmlError> {
    let mut parser = Parser::from_bytes(doc, options)?;
    let mut builder = TreeBuilder::located(&options);
    while let Some(e) = parser.next_event()? {
        builder.event_of(&parser, e)?;
    }
    builder.unparsed_entities(parser.unparsed_entities());
    let mut out = Vec::new();
    nodes(&builder.finish()?.root_handle(), &mut out);
    Ok(out)
}

/// Asserts that every way of reading `doc` agrees, and returns what
/// they saw.
fn same(doc: &[u8], options: ParseOptions<'_>, what: &str) -> Seen {
    let stream = drain(Parser::new(doc, options));
    let memory = drain(Parser::from_bytes(doc, options));
    assert_eq!(stream.2, memory.2, "error of {what}");
    assert_eq!(stream.1, memory.1, "document type of {what}");
    assert_eq!(stream.0.len(), memory.0.len(), "events of {what}");
    for (a, b) in stream.0.iter().zip(&memory.0) {
        assert_eq!(a, b, "in {what}");
    }
    // A handler is given the same, and before an error at most a text
    // more: the text the events would have joined with what follows.
    let (recorder, error) = handled(doc, options);
    assert_eq!(error, memory.2, "error a handler gets of {what}");
    let (given, more) = recorder
        .events
        .split_at(memory.0.len().min(recorder.events.len()));
    assert_eq!(
        given.len(),
        memory.0.len(),
        "events a handler gets of {what}"
    );
    for (a, (b, _)) in given.iter().zip(&memory.0) {
        assert_eq!(a, b, "to a handler in {what}");
    }
    match (&error, more) {
        (_, []) | (Some(_), [Event::Text(_)]) => {}
        _ => panic!("a handler gets more of {what}: {more:?}"),
    }
    // The tree a handler builds is the tree of the events.
    let from_events = tree_of_events(doc, options);
    let read = parse_tree(doc, options).map(|tree| {
        let mut out = Vec::new();
        nodes(&tree.root_handle(), &mut out);
        out
    });
    assert_eq!(from_events, read, "tree of {what}");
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
fn a_byte_that_is_not_utf8_at_every_place_of_a_long_document() {
    // Long enough for the check of the whole input to go several bytes at
    // a step, with characters of two, three and four bytes.
    let part = "<a b='é'>dům — 𝄞<b>žluťoučký kůň</b><!-- úpěl --><c d='ďábelské'/>ódy €</a>";
    let good = format!("<r>{}</r>", part.repeat(3));
    assert!(good.len() > 256);
    let (_, _, error) = same(good.as_bytes(), ParseOptions::default(), "as written");
    assert_eq!(error, None);
    for at in 0..good.len() {
        let mut doc = good.as_bytes().to_vec();
        doc[at] = 0xFF;
        let (_, _, error) = same(&doc, ParseOptions::default(), &format!("0xFF at {at}"));
        assert!(error.is_some(), "0xFF at {at}");
        // The document cut short, inside a character too.
        let cut = &good.as_bytes()[..at];
        let (_, _, error) = same(cut, ParseOptions::default(), &format!("cut at {at}"));
        assert!(error.is_some(), "cut at {at}");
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
