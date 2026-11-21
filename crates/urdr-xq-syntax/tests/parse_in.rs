//! `parse_expr_in` and `parse_sequence_type_in`: one expression or type
//! taken from a larger text, with spans into the whole text.

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use urdr_xq_syntax::ast::ExprKind;
use urdr_xq_syntax::{Language, ParseOptions, parse_expr_in, parse_sequence_type_in};

fn xpath() -> ParseOptions {
    ParseOptions {
        language: Language::XPath,
        ..ParseOptions::default()
    }
}

#[test]
fn spans_count_from_the_start_of_the_text() {
    let src = "<xsl:if test=\"$a = 1\"/> select=\"count(b)\"";
    let start = src.find("count").unwrap();
    let end = src.rfind('"').unwrap();
    let e = parse_expr_in(src, start..end, xpath()).unwrap();
    assert!(matches!(e.kind, ExprKind::FunctionCall { .. }));
    assert_eq!(e.span.start as usize, start);
    assert_eq!(e.span.end as usize, end);
}

#[test]
fn text_after_the_range_is_not_read() {
    let src = "1 + 2 garbage";
    let e = parse_expr_in(src, 0..5, xpath()).unwrap();
    assert_eq!(e.span.end, 5);
}

#[test]
fn errors_point_into_the_whole_text() {
    let src = "ignored text then: 1 +";
    let start = src.find('1').unwrap();
    let err = parse_expr_in(src, start..src.len(), xpath()).unwrap_err();
    assert_eq!(err.code(), "XPST0003");
    assert!(err.span().start as usize >= start, "{err:?}");
}

#[test]
fn trailing_tokens_are_an_error() {
    let src = "a b";
    assert!(parse_expr_in(src, 0..3, xpath()).is_err());
}

#[test]
fn bad_ranges_are_errors_not_panics() {
    assert!(parse_expr_in("abc", 2..10, xpath()).is_err());
    let (start, end) = (3, 2);
    assert!(parse_expr_in("abc", start..end, xpath()).is_err());
    assert!(parse_expr_in("é", 1..2, xpath()).is_err());
}

#[test]
fn sequence_types() {
    let src = "as=\"xs:integer*\"";
    let t = parse_sequence_type_in(src, 4..15, xpath()).unwrap();
    assert!(format!("{t:?}").contains("integer"));
    assert!(parse_sequence_type_in(src, 4..12, xpath()).is_ok());
    assert!(parse_sequence_type_in("xs:integer junk", 0..15, xpath()).is_err());
}
