//! The `urdr:default-collation` pragma: its body runs with another
//! default collation, which comparisons, string functions and `order by`
//! use; functions it calls keep their own.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

const CI: &str = "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";

/// Runs `q`, giving its result as text or its error code.
fn run(q: &str) -> String {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = match analyze_program(q, &ctx, &NoModules) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let options = LowerOptions {
        libraries: &program.libraries,
        places: &[],
        schemas: &program.schemas,
        ..LowerOptions::default()
    };
    let plan = match lower_with(&program.main, &options) {
        Ok(p) => p,
        Err(e) => return e.code.to_string(),
    };
    match evaluate_to_sequence(&plan, &DynamicContext::default()) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

#[test]
fn the_pragma_sets_the_default_collation_of_its_body() {
    let with = |body: &str| {
        format!(
            "declare namespace urdr = 'urn:urdr'; (# urdr:default-collation {CI} #) {{ {body} }}"
        )
    };
    assert_eq!(run("'A' eq 'a'"), "false");
    assert_eq!(
        run(&with("'A' eq 'a', 'A' = 'a', contains('ABC', 'b')")),
        "true true true"
    );
    assert_eq!(run(&with("distinct-values(('a', 'A')) => count()")), "1");
    assert_eq!(run(&with("default-collation()")), CI);
    // Not the functions the body calls.
    assert_eq!(
        run(&format!(
            "declare namespace urdr = 'urn:urdr'; \
             declare function local:eq($a, $b) {{ $a eq $b }}; \
             (# urdr:default-collation {CI} #) {{ local:eq('A', 'a') }}"
        )),
        "false"
    );
    assert_eq!(
        run(
            "declare namespace urdr = 'urn:urdr'; (# urdr:default-collation http://example.com/none #) { 1 }"
        ),
        "XQST0038"
    );
}

#[test]
fn an_inline_function_keeps_the_default_collation_it_is_written_under() {
    // Called outside the pragma, where the default is the codepoint
    // collation.
    let q = format!(
        "declare namespace urdr = 'urn:urdr';
         let $f := (# urdr:default-collation {CI} #) {{ function($a, $b) {{ $a = $b, default-collation() }} }}
         return ($f('A', 'a'), 'A' = 'a')"
    );
    assert_eq!(run(&q), format!("true {CI} false"));
}
