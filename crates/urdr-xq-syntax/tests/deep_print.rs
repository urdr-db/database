//! Printing must not nest deeper than the source: a query the parser accepts
//! must still parse after printing, however long its operator chains are.

use urdr_xq_syntax::{Language, ParseOptions, parse, print_module};

/// Returns whether the query parsed in either language.
fn round_trip(src: &str) -> bool {
    let mut parsed = false;
    for language in [Language::XPath, Language::XQuery] {
        let options = ParseOptions {
            language,
            ..ParseOptions::default()
        };
        if let Ok(module) = parse(src, options) {
            parsed = true;
            let printed = print_module(&module, language);
            if let Err(e) = parse(&printed, options) {
                panic!("printed query does not parse: {e}\n{src}\n{printed}");
            }
        }
    }
    parsed
}

#[test]
fn long_chains_print_shallow() {
    for n in [150, 395, 2000] {
        chains(n);
    }
    // Chains well inside the limit must still be accepted.
    assert!(round_trip(&vec!["$a"; 150].join(" + ")));
    assert!(round_trip(&format!("{}$g", "-".repeat(150))));
    assert!(round_trip(&format!("$a{}", "[1]".repeat(150))));
}

fn chains(n: usize) {
    round_trip(&format!("{}$g", "-".repeat(n)));
    round_trip(&format!("-----------\nc:*{}$g", "-".repeat(150)));
    for op in [
        " + ",
        " - ",
        " * ",
        " div ",
        " idiv ",
        " mod ",
        " or ",
        " and ",
        " || ",
        " union ",
        " | ",
        " intersect ",
        " except ",
        " ! ",
        "/",
        "//",
    ] {
        round_trip(&vec!["$a"; n].join(op));
    }
    round_trip(&format!("$a{}", " => f()".repeat(n)));
    round_trip(&format!("$a{}", "[1]".repeat(n)));
    round_trip(&format!("$a{}", "?b".repeat(n)));
    round_trip(&format!("$a{}", "(1)".repeat(n)));
    round_trip("$a instance of xs:integer");
}

#[test]
fn minimal_parentheses_keep_meaning() {
    for src in [
        "for $d in (/) return count($d)",
        "($x treat as xs:integer) + 1",
        "($x instance of item()*) * 2",
        "- -1 => abs()",
        "-(1 => abs())",
    ] {
        assert!(round_trip(src), "{src} does not parse");
    }
}
