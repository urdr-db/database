//! Static rules of XQuery and XPath Full Text 3.0 (FT-06).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_syntax::ast::{ExprKind, FtMatchOption, FtSelectionKind};
use urdr_xq_syntax::{Language, Version};

fn ctx() -> StaticContext {
    StaticContext::new(Language::XQuery, Version::V3_1)
}

fn ok(q: &str) {
    if let Err(e) = analyze_query(q, &ctx(), &NoModules) {
        panic!("{q}: {e}");
    }
}

fn code(q: &str) -> &'static str {
    match analyze_query(q, &ctx(), &NoModules) {
        Ok(_) => panic!("{q}: no error"),
        Err(e) => e.code(),
    }
}

#[test]
fn names_inside_selections_resolve() {
    ok("let $w := 'a' return 'a b' contains text { $w } weight { 1 } window 2 + 1 words");
    ok("for $x score $s in 1 let score $t := 2 return ($s, $t)");
    assert_eq!(code("'a' contains text { $undeclared }"), "XPST0008");
    assert_eq!(
        code("'a' contains text 'a' occurs exactly $n times"),
        "XPST0008"
    );
    assert_eq!(
        code("'a' contains text 'a' without content $none"),
        "XPST0008"
    );
    assert_eq!(code("$s"), "XPST0008");
    // A score variable is in scope only after its clause.
    assert_eq!(code("for $x score $s in $s return 1"), "XPST0008");
}

#[test]
fn one_option_of_each_group() {
    ok("'a' contains text 'a' using stemming using case sensitive");
    assert_eq!(
        code("'a' contains text 'a' using stemming using no stemming"),
        "FTST0019"
    );
    assert_eq!(
        code("declare ft-option using case sensitive using case insensitive; 1"),
        "FTST0019"
    );
    // Nested options and options of different selections may repeat.
    ok("'a' contains text ('a' using stemming) using no stemming");
    ok("declare ft-option using stemming; 'a' contains text 'a' using no stemming");
}

#[test]
fn extension_options_and_selections() {
    ok("declare namespace x = 'http://x'; 'a' contains text 'a' using option x:o 'v'");
    assert_eq!(code("'a' contains text 'a' using option o 'v'"), "XPST0081");
    assert_eq!(
        code("'a' contains text 'a' using option p:o 'v'"),
        "XPST0081"
    );
    ok("declare namespace x = 'http://x'; 'a' contains text (# x:p #) { 'a' }");
    assert_eq!(
        code("declare namespace x = 'http://x'; 'a' contains text (# x:p #) { }"),
        "XQST0079"
    );
}

#[test]
fn score_variable_names_differ_from_the_binding() {
    assert_eq!(code("for $x score $x in 1 return 1"), "XQST0089");
    assert_eq!(code("for $x at $i score $i in 1 return 1"), "XQST0089");
}

#[test]
fn ft_option_declarations_wrap_each_selection() {
    let m = analyze_query(
        "declare ft-option using stemming; declare ft-option using no stemming using language 'cs'; 'a' contains text 'b'",
        &ctx(),
        &NoModules,
    )
    .unwrap();
    let body = m.body.as_ref().unwrap();
    let ExprKind::FtContains { selection, .. } = &body.kind else {
        panic!("{:?}", body.kind);
    };
    let FtSelectionKind::WithOptions { options, .. } = &selection.kind else {
        panic!("{:?}", selection.kind);
    };
    // The later declaration's stemming option replaces the earlier one.
    assert_eq!(
        options,
        &[
            FtMatchOption::Stemming(false),
            FtMatchOption::Language("cs".into())
        ]
    );
}
