//! `write_events`: stored documents come back as written (invariant 21).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{ParseOptions, parse_to_events, parse_tree};
use urdr_xml_serialize::{canonical, write_events};

fn round_trip(input: &[u8]) -> String {
    let events = parse_to_events(input, ParseOptions::default()).unwrap();
    let written = write_events(&events);
    let again = parse_to_events(written.as_bytes(), ParseOptions::default())
        .unwrap_or_else(|e| panic!("{e}\n{written}"));
    assert_eq!(events, again, "\n{written}");
    let a = parse_tree(input, ParseOptions::default()).unwrap();
    let b = parse_tree(written.as_bytes(), ParseOptions::default()).unwrap();
    assert_eq!(canonical(&a.root_handle()), canonical(&b.root_handle()));
    written
}

#[test]
fn fixtures() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures");
    for name in ["haller1_0001-0017.xml", "Sermo_de_die_iudicii.xml"] {
        let input = std::fs::read(dir.join(name)).unwrap();
        let written = round_trip(&input);
        // Apart from whitespace the parser does not report (inside tags and
        // outside the document element), the text is the same.
        let squash = |s: &str| s.split_whitespace().collect::<String>();
        assert_eq!(
            squash(&written),
            squash(std::str::from_utf8(&input).unwrap()),
            "{name}"
        );
    }
}

#[test]
fn hand_made_markup_is_kept() {
    let doc = "<?xml version='1.0' encoding='UTF-8'?>\n\
        <!DOCTYPE r [\n<!ENTITY eacute '&#233;'>\n<!ENTITY sig '<b>ok</b>'>\n\
        <!ATTLIST r lang CDATA 'la'>\n]>\n\
        <r a='x&eacute;y' q='&quot;'>caf&eacute; a>b ]]&gt; <![CDATA[<raw> & ]]>&sig;<e/>\r\n<!--c--><?p d?></r>";
    let written = round_trip(doc.as_bytes());
    for kept in [
        "caf&eacute; a>b ]]&gt; ",
        "<![CDATA[<raw> & ]]>",
        "&sig;",
        "a=\"x&eacute;y\"",
        "<e/>",
        "<!--c--><?p d?>",
        "<!ENTITY eacute '&#233;'>",
    ] {
        assert!(written.contains(kept), "{kept} missing in\n{written}");
    }
    // The defaulted attribute is not written out.
    assert!(!written.contains("lang="), "{written}");
}

#[test]
fn the_declaration_names_the_encoding_written() {
    // Stored as ISO-8859-1, written as UTF-8: the declaration must say so,
    // or a parser reads the UTF-8 bytes of "é" as two Latin-1 letters.
    let input = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\n<r>caf\xe9</r>";
    let events = parse_to_events(input, ParseOptions::default()).unwrap();
    let written = write_events(&events);
    assert!(
        written.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"),
        "{written}"
    );
    let again = parse_tree(written.as_bytes(), ParseOptions::default()).unwrap();
    let a = parse_tree(input, ParseOptions::default()).unwrap();
    assert_eq!(canonical(&a.root_handle()), canonical(&again.root_handle()));
    assert!(canonical(&again.root_handle()).contains("café"));
    // A UTF-8 declaration stays as written.
    let lower = write_events(
        &parse_to_events(
            b"<?xml version='1.0' encoding='utf-8'?><r/>",
            ParseOptions::default(),
        )
        .unwrap(),
    );
    assert!(
        lower.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>"),
        "{lower}"
    );
}
