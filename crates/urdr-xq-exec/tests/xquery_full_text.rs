//! FT-06: `contains text` and score variables (XQuery and XPath Full Text
//! 3.0), evaluated without an index. The W3C Full Text test suite covers
//! the selections in depth (`urdr-qt3-runner/tests/xqftts.rs`); these
//! tests pin what Urdr decides itself: how text is cut, scores, limits
//! and the errors for missing resources.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const BOOKS: &str = r#"let $d := document { <books>
  <book n="1"><title>Improving the Usability of a Web Site</title>
    <p>Usability testing helps. Users test the <b>p</b>rototypes.</p>
    <note>A web site note.</note></book>
  <book n="2"><title>Web Usability</title><p>Nothing on testing here.</p></book>
</books> } return "#;

fn run(q: &str) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

fn value(q: &str) -> String {
    let q = format!("{BOOKS}{q}");
    run(&q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn error(q: &str) -> String {
    match run(&format!("{BOOKS}{q}")) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

#[test]
fn selections() {
    assert_eq!(
        value(r#"$d//book[. contains text "web site"]/@n/string()"#),
        "1"
    );
    assert_eq!(
        value(r#"$d//book[. contains text "USABILITY"]/@n/string()"#),
        "1 2"
    );
    assert_eq!(
        value(
            r#"$d//book[. contains text "usability" ftand "testing" window 3 words]/@n/string()"#
        ),
        "1"
    );
    assert_eq!(
        value(r#"$d//book[. contains text "testing" ftand ftnot "nothing"]/@n/string()"#),
        "1"
    );
    assert_eq!(
        value(
            r#"$d//book[. contains text "test" occurs at least 2 times using stemming]/@n/string()"#
        ),
        "1"
    );
    assert_eq!(
        value(
            r#"$d//book[. contains text "us.*y" using wildcards ftand "web" ordered]/@n/string()"#
        ),
        "1"
    );
    // Words to search for can come from an expression, and the focus is
    // that of the `contains text` expression.
    assert_eq!(
        value(r#"$d//book[title contains text { string(@n) || "x", "web" } any]/@n/string()"#),
        "1 2"
    );
    // A string is searched as text too.
    assert_eq!(
        value(r#""One two. Three." contains text "two three""#),
        "true"
    );
}

#[test]
fn markup_inside_a_word_does_not_split_it() {
    assert_eq!(
        value(r#"$d//p[. contains text "prototypes"] ! ../@n/string()"#),
        "1"
    );
    // An element boundary is a paragraph break.
    assert_eq!(
        value(r#"$d//book[. contains text "site" ftand "note" same paragraph]/@n/string()"#),
        "1"
    );
    assert_eq!(
        value(r#"$d//book[. contains text "helps" ftand "web" same paragraph]/@n/string()"#),
        ""
    );
}

#[test]
fn without_content() {
    assert_eq!(
        value(r#"$d//book[. contains text "note" without content .//note]/@n/string()"#),
        ""
    );
    assert_eq!(
        value(r#"$d//book[. contains text "testing" without content .//title]/@n/string()"#),
        "1 2"
    );
    assert_eq!(
        error(r#"$d contains text "x" without content "note""#),
        "err:XPTY0004"
    );
}

#[test]
fn match_options() {
    assert_eq!(
        value(r#"$d//book[. contains text "web" using case sensitive]/@n/string()"#),
        "1"
    );
    assert_eq!(
        value(
            r#"$d//book[. contains text "usability of web" using stop words ("of", "a")]/@n/string()"#
        ),
        ""
    );
    assert_eq!(
        value(
            r#"$d//book[. contains text "usability of a web" using stop words ("of", "a")]/@n/string()"#
        ),
        "1"
    );
    // The prolog's options apply unless a selection says otherwise.
    assert_eq!(
        run(r#"declare ft-option using stemming; "Users tested it" contains text "test""#).unwrap(),
        "true"
    );
}

#[test]
fn scores() {
    // A score is between 0 and 1, 0 exactly when nothing matches, and
    // higher when the selection matches more often.
    assert_eq!(
        value(
            r#"for $b score $s in $d//book[. contains text "usability"]
               order by $s descending return $b/@n/string()"#
        ),
        "1 2"
    );
    assert_eq!(
        value(
            r#"for $b in $d//book
               let score $s := $b contains text "testing" ftand "helps"
               return $s gt 0 and $s le 1"#
        ),
        "true false"
    );
    assert_eq!(
        value(r#"let score $s := $d//book[. contains text "nowhere"] return $s"#),
        "0"
    );
    // Weights are checked (from -1000 to 1000) but do not change scores.
    assert_eq!(
        error(r#""a" contains text "a" weight { 1001 }"#),
        "err:FTDY0016"
    );
    assert_eq!(value(r#""a" contains text "a" weight { -2.5 }"#), "true");
}

#[test]
fn errors() {
    // There are no available documents here, so no thesaurus or
    // stop-word list can be found.
    assert_eq!(
        error(r#""a" contains text "a" using thesaurus at "http://example.com/t""#),
        "err:FTST0018"
    );
    assert_eq!(
        error(r#""a" contains text "a" using stop words at "http://example.com/s""#),
        "err:FTST0008"
    );
    assert_eq!(
        error(r#""a" contains text "a" using language "x""#),
        "err:FTST0009"
    );
    assert_eq!(
        error(r#""a" contains text "a" using language "1 2""#),
        "err:XPTY0004"
    );
    assert_eq!(error(r#""a" contains text { 1 }"#), "err:XPTY0004");
    assert_eq!(
        error(r#""a" contains text "a.{2" using wildcards"#),
        "err:FTDY0020"
    );
    assert_eq!(
        error(r#""a b" contains text "a" not in ("a" ftand ftnot "b")"#),
        "err:FTDY0017"
    );
    // Combining matches is bounded: every pair of matches of one word in
    // 400 words is too many.
    assert_eq!(
        error(r#"string-join((1 to 400) ! "a", " ") contains text "a" ftand "a" ftand "a""#),
        "urdr:LIMT0001"
    );
}
