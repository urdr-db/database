//! FT-05: phrases across element boundaries, and the folio, column and
//! line of each word.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_fulltext::{FtQuery, FullTextDef, FullTextHandle, Location, Locator, read_unit};
use urdr_xdm::{NodeKey, TreeSource};
use urdr_xml_parse::{ParseOptions, parse_tree};

fn loc(page: Option<&str>, column: Option<&str>, line: Option<&str>) -> Location {
    Location {
        page: page.map(str::to_owned),
        column: column.map(str::to_owned),
        line: line.map(str::to_owned),
    }
}

/// Every element named `local` of `tree`, in document order.
fn all<T: TreeSource + ?Sized>(tree: &T, local: &str) -> Vec<NodeKey> {
    let mut out = Vec::new();
    let mut stack = vec![tree.root()];
    while let Some(k) = stack.pop() {
        if tree.name(k).is_some_and(|q| q.local_name() == local) {
            out.push(k);
        }
        let from = stack.len();
        let mut c = tree.first_child(k);
        while let Some(x) = c {
            stack.push(x);
            c = tree.next_sibling(x);
        }
        stack[from..].reverse();
    }
    out
}

/// The location of each word of the `p` units of `xml`.
fn locations(xml: &str) -> Vec<(String, Location)> {
    let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
    let def = FullTextDef::elements("p");
    let mut out = Vec::new();
    for p in all(&*tree, "p") {
        let unit = read_unit(&*tree, p, &def, &def.analysis());
        let locator = Locator::new(&*tree, p, &unit);
        for t in &unit.tokens {
            out.push((t.term.clone(), locator.at(t.start)));
        }
    }
    out
}

#[test]
fn words_are_on_the_page_column_and_line_of_the_milestones_before_them() {
    let xml = "<body><pb n='1r'/><p>a<lb/>b c<lb n='7'/>d</p>\
               <p>e<cb n='b'/><lb/>f<pb n='1v'/>g<lb/>h</p></body>";
    let got = locations(xml);
    let want = [
        ("a", loc(Some("1r"), None, None)),
        ("b", loc(Some("1r"), None, Some("1"))),
        ("c", loc(Some("1r"), None, Some("1"))),
        ("d", loc(Some("1r"), None, Some("7"))),
        // The next unit starts where the last one left off.
        ("e", loc(Some("1r"), None, Some("7"))),
        // A column restarts the line count.
        ("f", loc(Some("1r"), Some("b"), Some("1"))),
        ("g", loc(Some("1v"), None, None)),
        ("h", loc(Some("1v"), None, Some("1"))),
    ];
    let want: Vec<(String, Location)> = want.into_iter().map(|(w, l)| (w.into(), l)).collect();
    assert_eq!(got, want);
}

#[test]
fn a_word_broken_across_a_page_is_on_the_page_it_starts() {
    let got = locations("<body><pb n='1r'/><p>ne<pb n='1v' break='no'/>be zeme</p></body>");
    assert_eq!(got[0], ("nebe".into(), loc(Some("1r"), None, None)));
    assert_eq!(got[1], ("zeme".into(), loc(Some("1v"), None, None)));
}

#[test]
fn milestone_elements_with_a_unit_count_too() {
    let xml = "<body><milestone unit='folio' n='3r'/><p>a\
               <milestone unit='line'/>b<milestone unit='chapter' n='9'/>c</p></body>";
    let got = locations(xml);
    assert_eq!(got[0].1, loc(Some("3r"), None, None));
    assert_eq!(got[1].1, loc(Some("3r"), None, Some("1")));
    assert_eq!(got[2].1, loc(Some("3r"), None, Some("1")));
    // Other vocabularies' `pb` do not count.
    let got = locations("<body xmlns='urn:x'><pb n='1'/><p>a</p></body>");
    assert_eq!(got[0].1, Location::default());
}

#[test]
fn the_sermon_finds_phrases_across_quote_and_page_and_gives_the_folio() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/fixtures/Sermo_de_die_iudicii.xml"
    );
    let xml = std::fs::read(path).unwrap();
    let tree = parse_tree(&xml, ParseOptions::default()).unwrap();
    let def = FullTextDef::elements("p");
    let handle = FullTextHandle::unindexed(def.clone());
    let ps = all(&*tree, "p");
    let units: Vec<_> = ps.iter().map(|&p| handle.read_tree(&*tree, p)).collect();
    let check = |phrase: &str, page: &str| {
        let q = FtQuery::Words(phrase.into());
        let hits = handle.search_units(&units, &q).unwrap();
        assert_eq!(hits.len(), 1, "{phrase}");
        let (i, _) = hits[0];
        let terms = handle.highlight_terms(&q);
        let unit = &units[i];
        let first = unit
            .tokens
            .iter()
            .find(|t| terms.exact.contains(&t.term))
            .unwrap();
        let at = Locator::new(&*tree, ps[i], unit).at(first.start);
        assert_eq!(at.page.as_deref(), Some(page), "{phrase}");
    };
    // Across the end of a `quote`.
    check("diabolo et angelis eius Mt", "46v");
    // Across the start of a `quote`: "saltabunt <quote>de aquis".
    check("saltabunt de aquis niveis", "47r");
    // Across a page break in the middle of a paragraph.
    check("erunt in inferno qui sunt quinque", "47r");
    check("quinque ut demonstratum", "47v");
    // A paragraph that starts with a page break.
    check("difficile est ymmo impossibile", "47r");
}
