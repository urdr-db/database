//! `urdr:analyze-string` (decision `analyze-string-zero-length`):
//! `fn:analyze-string` with zero-length matches allowed.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())
        .map_err(|e| e.code_name().1.to_owned())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn zero_length_matches_are_empty_match_elements() {
    assert_eq!(
        run(
            r#"urdr:analyze-string("a&#10;&#10;b", "^$", "m")/*/(local-name() || ":" || string())"#
        )
        .unwrap(),
        "non-match:a\n match: non-match:\nb"
    );
    assert_eq!(
        run(r#"string-join(urdr:analyze-string("abc", "")/fn:non-match, " ")"#).unwrap(),
        "a b c"
    );
    // A zero-length match where the previous match ended is not reported.
    assert_eq!(
        run(r#"count(urdr:analyze-string("aab", "a*")/fn:match)"#).unwrap(),
        "2"
    );
}

#[test]
fn other_matches_are_as_fn_analyze_string_gives_them() {
    let q = r#"serialize(urdr:analyze-string("2026-11", "(\d+)-(\d+)")) eq serialize(analyze-string("2026-11", "(\d+)-(\d+)"))"#;
    assert_eq!(run(q).unwrap(), "true");
    // fn:analyze-string still rejects such a regex.
    assert_eq!(
        run(r#"analyze-string("abc", "")"#),
        Err("FORX0003".to_owned())
    );
}
