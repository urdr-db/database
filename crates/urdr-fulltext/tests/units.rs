//! FT-02: how a unit's text is read: words break at elements, inline
//! elements join, skipped elements vanish, a choice keeps one reading and
//! `xml:lang` picks the analyzer of each run.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_fulltext::{FullTextDef, Language, TEI_NS, read_unit};
use urdr_index::NameTest;
use urdr_xdm::{NodeKey, TreeSource};
use urdr_xml_parse::{ParseOptions, parse_tree};

/// The terms of the document element of `xml`, read with `def`.
fn terms_with(xml: &str, def: &FullTextDef) -> Vec<String> {
    let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
    let root: NodeKey = tree.first_child(tree.root()).unwrap();
    let unit = read_unit(&*tree, root, def, &def.analysis());
    for t in &unit.tokens {
        // Byte ranges point at the word in the unit's text.
        let word = &unit.text[t.start..t.end];
        assert!(!word.is_empty(), "{t:?} in {:?}", unit.text);
    }
    unit.tokens.into_iter().map(|t| t.term).collect()
}

fn terms(xml: &str) -> Vec<String> {
    terms_with(xml, &FullTextDef::elements("entry"))
}

#[test]
fn words_break_at_elements_that_are_not_inline() {
    assert_eq!(
        terms("<entry><orth>pes</orth><pos>n</pos></entry>"),
        ["pes", "n"]
    );
    assert_eq!(terms("<entry>do<x>m</x>us</entry>"), ["do", "m", "us"]);
}

#[test]
fn inline_elements_join_the_word_around_them() {
    assert_eq!(
        terms("<entry>Ma<hi>r</hi>tin pes</entry>"),
        ["martin", "pes"]
    );
    let tei = format!("<entry xmlns='{TEI_NS}'>Ma<hi>r</hi>tin</entry>");
    assert_eq!(terms(&tei), ["martin"]);
    // Another vocabulary's `hi` is not on the default list.
    let other = "<entry xmlns='urn:x'>Ma<hi>r</hi>tin</entry>";
    assert_eq!(terms(other), ["ma", "r", "tin"]);
    // A collection may add its own.
    let mut def = FullTextDef::elements("entry");
    def.inline.push(NameTest {
        uri: None,
        local: Some("x".into()),
    });
    assert_eq!(terms_with("<entry>do<x>m</x>us</entry>", &def), ["domus"]);
}

#[test]
fn skipped_elements_are_left_out() {
    let mut def = FullTextDef::elements("entry");
    def.skip.push(NameTest::local("note"));
    assert_eq!(
        terms_with("<entry>pes<note>poznámka</note> kočka</entry>", &def),
        ["pes", "kocka"]
    );
}

#[test]
fn a_choice_keeps_the_preferred_reading() {
    assert_eq!(
        terms("<entry>ait <choice><abbr>dns</abbr><expan>dominus</expan></choice> meus</entry>"),
        ["ait", "dominus", "meus"]
    );
    // Inside a word, and with the preferred reading second.
    assert_eq!(
        terms("<entry>do<choice><sic>n</sic><corr>m</corr></choice>us</entry>"),
        ["domus"]
    );
    // No preferred reading: the first.
    assert_eq!(
        terms("<entry><choice><unclear>a1</unclear><unclear>b1</unclear></choice></entry>"),
        ["a1"]
    );
    // Preferring the original instead.
    let mut def = FullTextDef::elements("entry");
    def.prefer = vec![NameTest::local("abbr")];
    assert_eq!(
        terms_with(
            "<entry><choice><abbr>dns</abbr><expan>dominus</expan></choice></entry>",
            &def
        ),
        ["dns"]
    );
}

#[test]
fn xml_lang_picks_the_analyzer_of_each_run() {
    // Latin text gets the medieval rules; the Czech run does not, and the
    // language change breaks the word even inside an inline element.
    let xml = "<entry xml:lang='cs'>nebe <hi xml:lang='la'>caelum</hi>caelum</entry>";
    assert_eq!(terms(xml), ["nebe", "celum", "caelum"]);
    // Inherited from an ancestor of the unit.
    let tree = parse_tree(
        b"<r xml:lang='la'><entry>caelum</entry></r>",
        ParseOptions::default(),
    )
    .unwrap();
    let r = tree.first_child(tree.root()).unwrap();
    let entry = tree.first_child(r).unwrap();
    let def = FullTextDef::elements("entry");
    let unit = read_unit(&*tree, entry, &def, &def.analysis());
    assert_eq!(unit.tokens[0].term, "celum");
    // Rules off for the collection.
    let mut def = FullTextDef::elements("entry");
    def.latin_rules = false;
    def.language = Language::Latin;
    assert_eq!(terms_with("<entry>caelum</entry>", &def), ["caelum"]);
}

#[test]
fn positions_continue_across_runs_and_text_joins_runs_with_a_space() {
    let tree = parse_tree(
        b"<entry><orth>pes</orth><pos>n</pos> <def>a dog</def></entry>",
        ParseOptions::default(),
    )
    .unwrap();
    let root = tree.first_child(tree.root()).unwrap();
    let def = FullTextDef::elements("entry");
    let unit = read_unit(&*tree, root, &def, &def.analysis());
    let pos: Vec<u32> = unit.tokens.iter().map(|t| t.position).collect();
    assert_eq!(pos, [0, 1, 2, 3]);
    assert!(unit.text.starts_with("pes n"), "{:?}", unit.text);
    assert!(!unit.text.ends_with(' '));
}

#[test]
fn milestones_with_break_no_join_the_word_around_them() {
    // FT-05: a word broken across a line, column or page.
    assert_eq!(
        terms("<entry>bene<lb break='no'/>dicite</entry>"),
        ["benedicite"]
    );
    // Indentation and a transcribed hyphen around the break are dropped.
    let xml = "<entry>bene-\n   <lb break='no'/>\n   dicite domino</entry>";
    assert_eq!(terms(xml), ["benedicite", "domino"]);
    for m in ["pb", "cb", "gb", "milestone"] {
        let xml = format!("<entry>ne<{m} n='2' break='no'/>be</entry>");
        assert_eq!(terms(&xml), ["nebe"], "{m}");
    }
    let tei = format!("<entry xmlns='{TEI_NS}'>ne<lb break='no'/>be</entry>");
    assert_eq!(terms(&tei), ["nebe"]);
    // The joined part may start inside an inline element.
    assert_eq!(
        terms("<entry>ne<lb break='no'/><hi>be</hi> a</entry>"),
        ["nebe", "a"]
    );
    // Without `break="no"`, or with another value, milestones break words.
    assert_eq!(terms("<entry>ne<lb/>be</entry>"), ["ne", "be"]);
    assert_eq!(
        terms("<entry>ne<lb break='maybe'/>be</entry>"),
        ["ne", "be"]
    );
    assert_eq!(terms("<entry>ne<lb break='yes'/>be</entry>"), ["ne", "be"]);
    // Another vocabulary's `lb` breaks.
    assert_eq!(
        terms("<entry xmlns='urn:x'>ne<lb break='no'/>be</entry>"),
        ["ne", "be"]
    );
    // Whitespace after the joined word still separates the next one.
    assert_eq!(
        terms("<entry>ne<lb break='no'/>be  zeme</entry>"),
        ["nebe", "zeme"]
    );
}

#[test]
fn joined_words_keep_byte_ranges_into_the_text() {
    let tree = parse_tree(
        b"<entry>v ne-\n  <lb break='no'/>  bi</entry>",
        ParseOptions::default(),
    )
    .unwrap();
    let root = tree.first_child(tree.root()).unwrap();
    let def = FullTextDef::elements("entry");
    let unit = read_unit(&*tree, root, &def, &def.analysis());
    assert_eq!(unit.text, "v nebi");
    let pos: Vec<u32> = unit.tokens.iter().map(|t| t.position).collect();
    assert_eq!(pos, [0, 1]);
}
