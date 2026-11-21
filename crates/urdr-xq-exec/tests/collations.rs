//! Collations a host defines under its own URIs (`LowerOptions::collations`).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

const BLIND: &str = "http://example.com/blind";

fn run(q: &str, default: Option<&str>) -> Result<String, DynamicError> {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.collations.push(BLIND.to_owned());
    let program = analyze_program(q, &ctx, &NoModules).unwrap();
    let collations = [(
        BLIND.to_owned(),
        "http://www.w3.org/2013/collation/UCA?strength=secondary".to_owned(),
    )];
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            default_collation: default,
            collations: &collations,
            ..LowerOptions::default()
        },
    )
    .map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    Ok(seq
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            _ => "?".into(),
        })
        .collect::<Vec<_>>()
        .join(" "))
}

#[test]
fn host_collation_by_name() {
    let q = format!("compare('ABC', 'abc', '{BLIND}'), sort(('b', 'A', 'a', 'B'), '{BLIND}')");
    assert_eq!(run(&q, None).unwrap(), "0 A a b B");
    // Unknown elsewhere: the codepoint collation compares case.
    assert_eq!(run("compare('ABC', 'abc')", None).unwrap(), "-1");
}

#[test]
fn host_collation_as_default() {
    let q = format!("declare default collation '{BLIND}'; 'A' = 'a', default-collation()");
    assert_eq!(run(&q, None).unwrap(), format!("true {BLIND}"));
    assert_eq!(run("'A' = 'a'", Some(BLIND)).unwrap(), "true");
    let q = format!(
        "for $s in ('b', 'A', 'a') group by $k := $s collation '{BLIND}' \
         order by $k collation '{BLIND}' return count($s)"
    );
    assert_eq!(run(&q, None).unwrap(), "2 1");
}

#[test]
fn other_uris_stay_unknown() {
    let e = run("compare('a', 'b', 'http://example.com/other')", None).unwrap_err();
    assert_eq!(e.prefixed_code(), "err:FOCH0002");
}
