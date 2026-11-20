//! Golden tokens over both fixtures (FT-01): the words of each language,
//! as the analyzer chosen by the inherited `xml:lang` gives them. An index
//! stores these terms, so a change here must bump `ANALYZER_VERSION` (or
//! `urdr_collation::FOLD_VERSION`) so indexes rebuild. Rewrite the expected
//! files with `URDR_BLESS=1 cargo test -p urdr-fulltext --test golden` only
//! after doing that.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use urdr_fulltext::{ANALYZER_VERSION, AnalysisConfig, Language, Token};
use urdr_xml_parse::{Event, ParseOptions, parse_to_events};

/// Tokens per language: the analyzer by inherited `xml:lang`, positions
/// running through the whole document.
fn tokens(xml: &[u8], config: &AnalysisConfig) -> BTreeMap<Language, Vec<Token>> {
    let mut langs: Vec<Option<String>> = vec![None];
    let mut out: BTreeMap<Language, Vec<Token>> = BTreeMap::new();
    let mut position = 0;
    for e in parse_to_events(xml, ParseOptions::default()).unwrap() {
        match e {
            Event::StartElement(s) => {
                let own = s
                    .attributes
                    .iter()
                    .find(|a| a.name.prefix.as_deref() == Some("xml") && a.name.local == "lang")
                    .map(|a| a.value.clone());
                let inherited = own.or_else(|| langs.last().cloned().flatten());
                langs.push(inherited);
            }
            Event::EndElement(_) => {
                langs.pop();
            }
            Event::Text(t) | Event::CData(t) => {
                let a = config.analyzer_for(langs.last().cloned().flatten().as_deref());
                let list = out.entry(a.language()).or_default();
                a.analyze_into(&t, &mut position, list);
            }
            _ => {}
        }
    }
    out
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/fixtures")
            .join(name),
    )
    .unwrap()
}

fn report(xml: &[u8], config: &AnalysisConfig) -> String {
    let mut s = String::new();
    for (lang, list) in tokens(xml, config) {
        let distinct: BTreeSet<&str> = list.iter().map(|t| t.term.as_str()).collect();
        let stops = list.iter().filter(|t| t.stop).count();
        writeln!(
            s,
            "[{lang}] {} words, {stops} stop words, {} distinct",
            list.len(),
            distinct.len()
        )
        .unwrap();
        for line in list.iter().take(60).collect::<Vec<_>>().chunks(10) {
            let words: Vec<String> = line
                .iter()
                .map(|t| {
                    if t.stop {
                        format!("({})", t.term)
                    } else {
                        t.term.clone()
                    }
                })
                .collect();
            writeln!(s, "  {}", words.join(" ")).unwrap();
        }
    }
    s
}

fn check(name: &str, config: &AnalysisConfig) {
    let got = report(&fixture(name), config);
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.txt"));
    if std::env::var_os("URDR_BLESS").is_some() {
        std::fs::write(&path, &got).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap();
    assert_eq!(got, want, "tokens of {name} changed; see the module docs");
}

#[test]
fn analyzer_version_is_pinned() {
    assert_eq!(ANALYZER_VERSION, 1);
}

#[test]
fn dictionary_tokens_are_pinned() {
    // The dictionary has no `xml:lang`: its collection says Czech.
    check(
        "haller1_0001-0017.xml",
        &AnalysisConfig::new(Language::Czech),
    );
}

#[test]
fn edition_tokens_are_pinned() {
    check("Sermo_de_die_iudicii.xml", &AnalysisConfig::default());
}

#[test]
fn medieval_spellings_in_the_edition_meet() {
    let xml = fixture("Sermo_de_die_iudicii.xml");
    let latin = tokens(&xml, &AnalysisConfig::default())
        .remove(&Language::Latin)
        .unwrap();
    let a = AnalysisConfig::default();
    let la = a.analyzer(Language::Latin);
    // Search forms are stable: normalizing an indexed term again gives it
    // back, so a search typed in that form finds it.
    for t in &latin {
        let n = la.normalize(&t.term);
        assert_eq!(n, t.term);
    }
    // The edition writes `celum`; the classical `caelum` finds it.
    assert!(latin.iter().any(|t| t.term == la.normalize("caelum")));
}
