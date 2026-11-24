//! XQuery and XPath Full Text 3.0 syntax (FT-06), written as canonical
//! printouts, and every query of the W3C Full Text test suite when it
//! has been fetched.

use std::path::{Path, PathBuf};

use urdr_xq_syntax::{Language, ParseOptions, parse, print_module};

fn ft(src: &str) -> String {
    match parse(src, ParseOptions::default()) {
        Ok(m) => print_module(&m, Language::XQuery),
        Err(e) => panic!("{src:?}: {e}"),
    }
}

fn err(src: &str) -> &'static str {
    match parse(src, ParseOptions::default()) {
        Ok(m) => panic!("{src:?} parsed: {m:?}"),
        Err(e) => e.code(),
    }
}

/// Prints, parses the printout again and checks that it prints the same.
fn round_trip(src: &str) {
    let once = ft(src);
    assert_eq!(ft(&once), once, "{src:?}");
}

#[test]
fn words_and_any_all() {
    assert_eq!(ft("$t contains text 'dog'"), "$t contains text \"dog\"");
    assert_eq!(
        ft("$t contains text {'a', 'b'} all words"),
        "$t contains text { (\"a\", \"b\") } all words"
    );
    assert_eq!(
        ft("$t contains text 'a b' phrase occurs at least 2 times"),
        "$t contains text \"a b\" phrase occurs at least 2 times"
    );
    assert_eq!(
        ft("$t contains text 'a' any word occurs from 1 to 1 + 2 times"),
        "$t contains text \"a\" any word occurs from 1 to 1 + 2 times"
    );
}

#[test]
fn operators() {
    assert_eq!(
        ft("$t contains text 'a' ftand 'b' ftor ftnot 'c'"),
        "$t contains text (\"a\" ftand \"b\") ftor (ftnot \"c\")"
    );
    assert_eq!(
        ft("$t contains text 'a' not in 'a b' not in 'a c'"),
        "$t contains text \"a\" not in \"a b\" not in \"a c\""
    );
    assert_eq!(
        ft("$t contains text ('a' ftor 'b') ftand 'c'"),
        "$t contains text (\"a\" ftor \"b\") ftand \"c\""
    );
}

#[test]
fn positional_filters() {
    assert_eq!(
        ft("$t contains text 'a' ftand 'b' ordered window 5 words same sentence"),
        "$t contains text \"a\" ftand \"b\" ordered window 5 words same sentence"
    );
    assert_eq!(
        ft("$t contains text ('a' ftand 'b' distance at most 2 paragraphs) at start"),
        "$t contains text (\"a\" ftand \"b\" distance at most 2 paragraphs) at start"
    );
    assert_eq!(
        ft("$t contains text 'a' entire content different paragraph at end"),
        "$t contains text \"a\" entire content different paragraph at end"
    );
}

#[test]
fn match_options_and_weights() {
    assert_eq!(
        ft(
            "$t contains text 'dog' using stemming using case sensitive using diacritics insensitive weight {0.5}"
        ),
        "$t contains text \"dog\" using stemming using case sensitive using diacritics insensitive weight { 0.5 }"
    );
    assert_eq!(
        ft(
            "$t contains text 'a' using language 'cs' using wildcards using no thesaurus using uppercase"
        ),
        "$t contains text \"a\" using language \"cs\" using wildcards using no thesaurus using uppercase"
    );
    assert_eq!(
        ft("$t contains text 'a' using thesaurus at 'http://x' relationship 'NT' at most 2 levels"),
        "$t contains text \"a\" using thesaurus (at \"http://x\" relationship \"NT\" at most 2 levels)"
    );
    assert_eq!(
        ft("$t contains text 'a' using thesaurus (default, at 'u')"),
        "$t contains text \"a\" using thesaurus (default, at \"u\")"
    );
    assert_eq!(
        ft("$t contains text 'a' using stop words ('the', 'of') union at 'u' except ('of')"),
        "$t contains text \"a\" using stop words (\"the\", \"of\") union at \"u\" except (\"of\")"
    );
    assert_eq!(
        ft(
            "$t contains text 'a' using stop words default using no stop words using option x:y 'z'"
        ),
        "$t contains text \"a\" using stop words default using no stop words using option x:y \"z\""
    );
}

#[test]
fn contains_text_in_expressions() {
    assert_eq!(
        ft("//book[title contains text 'dog' without content .//note]"),
        "//child::book[child::title contains text \"dog\" without content .//child::note]"
    );
    // `contains text` binds tighter than a comparison and looser than `||`.
    assert_eq!(
        ft("'a' || 'b' contains text 'ab' = true()"),
        "(\"a\" || \"b\" contains text \"ab\") = true()"
    );
    assert_eq!(
        ft("(# x:p #) {1} and . contains text (# x:q c #) {'a'}"),
        "(# x:p#) {1} and . contains text (# x:q c #) { \"a\" }"
    );
}

#[test]
fn score_variables() {
    assert_eq!(
        ft(
            "for $b score $s in //b, $c in 1 let score $t := $b contains text 'x', $u := 2 return $s"
        ),
        "for $b score $s in //child::b for $c in 1 let score $t := $b contains text \"x\" let $u := 2 return $s"
    );
    assert_eq!(
        ft("for $a at $i score $s in 1 return $s"),
        "for $a at $i score $s in 1 return $s"
    );
}

#[test]
fn ft_option_declaration() {
    assert_eq!(
        ft("declare ft-option using stemming using case sensitive; 1"),
        "declare ft-option using stemming using case sensitive;\n1"
    );
}

#[test]
fn errors() {
    assert_eq!(err("$t contains text"), "XPST0003");
    assert_eq!(err("$t contains text 'a' window 2"), "XPST0003");
    assert_eq!(err("$t contains text 'a' using"), "XPST0003");
    assert_eq!(err("$t contains text 'a' using stop words"), "XPST0003");
    assert_eq!(err("declare ft-option; 1"), "XPST0003");
}

#[test]
fn round_trips() {
    for src in [
        "$t contains text ftnot ('a' using stemming) not in 'b' weight {2}",
        "$t contains text (('a' ordered) window 3 words) distance exactly 1 words",
        "$t contains text 'a' ftor 'b' ftor 'c' ordered",
        "$t contains text 'a' using thesaurus default",
    ] {
        round_trip(src);
    }
}

fn xqftts_dir() -> PathBuf {
    match std::env::var_os("URDR_XQFTTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xqftts"),
    }
}

fn queries(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            queries(&p, out);
        } else if p.extension().is_some_and(|x| x == "xq") {
            out.push(p);
        }
    }
}

/// Every query of the suite parses and its printout parses to the same
/// printout, except the queries the catalog allows a syntax error from
/// (`XPST0003` among the expected errors), which are not checked here.
#[test]
fn every_xqftts_query_parses() {
    let dir = xqftts_dir();
    let catalog = dir.join("XQFTTSCatalog.xml");
    let Ok(catalog) = std::fs::read_to_string(&catalog) else {
        eprintln!("SKIPPED: XQFTTS not found in {}", dir.display());
        return;
    };
    // Query names of the test cases that allow `XPST0003`.
    let parse_errors: Vec<&str> = catalog
        .split("<test-case")
        .skip(1)
        .filter(|c| c.contains(">XPST0003<"))
        .filter_map(|c| c.split("<query name=\"").nth(1)?.split('"').next())
        .collect();
    let mut files = Vec::new();
    queries(&dir.join("Queries/XQuery"), &mut files);
    assert!(!files.is_empty());
    let mut failures = Vec::new();
    for f in files {
        let name = f.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if parse_errors.contains(&name) {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&f) else {
            continue;
        };
        match parse(&src, ParseOptions::default()) {
            Ok(m) => {
                let once = print_module(&m, Language::XQuery);
                match parse(&once, ParseOptions::default()) {
                    Ok(m2) => {
                        let twice = print_module(&m2, Language::XQuery);
                        if twice != once {
                            failures.push(format!("{name}: printout changes\n{once}\n{twice}"));
                        }
                    }
                    Err(e) => failures.push(format!("{name}: printout fails: {e}\n{once}")),
                }
            }
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
