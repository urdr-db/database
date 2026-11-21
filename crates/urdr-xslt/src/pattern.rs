//! Patterns (section 5.5 of the specification).
//!
//! A pattern is parsed as an XPath expression, then checked against the
//! pattern grammar: unions, intersections and differences of path patterns
//! built from forward axis steps, optionally rooted at `/`, a variable or
//! one of the functions `doc`, `id`, `element-with-id`, `key` and `root`;
//! or a predicate pattern `.[...]`.

use urdr_xq_syntax::Span;
use urdr_xq_syntax::ast::{Argument, Axis, BinaryOp, Expr, ExprKind, StepKind};

use crate::error::XsltError;
use crate::names::{FN_NS, XSLT_NS};

type R = std::result::Result<(), (XsltError, Span)>;

fn not_a_pattern(span: Span, why: &str) -> R {
    Err((
        XsltError::new("XTSE0340", format!("not a valid pattern: {why}")),
        span,
    ))
}

/// Checks that `e` has the form of a pattern.
///
/// # Errors
/// `XTSE0340` with the span of the offending part.
pub fn check(e: &Expr) -> R {
    match &e.kind {
        ExprKind::Filter { base, .. } if is_context_filter(base) => Ok(()),
        ExprKind::ContextItem => Ok(()),
        _ => union(e),
    }
}

fn is_context_filter(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::ContextItem => true,
        ExprKind::Filter { base, .. } => is_context_filter(base),
        _ => false,
    }
}

fn union(e: &Expr) -> R {
    match &e.kind {
        ExprKind::Binary {
            op: BinaryOp::Union | BinaryOp::Intersect | BinaryOp::Except,
            lhs,
            rhs,
        } => {
            union(lhs)?;
            union(rhs)
        }
        _ => path(e),
    }
}

fn path(e: &Expr) -> R {
    match &e.kind {
        ExprKind::Path { steps, .. } => {
            for (i, s) in steps.iter().enumerate() {
                match &s.kind {
                    StepKind::Axis { axis, .. } => {
                        if !matches!(
                            axis,
                            Axis::Child
                                | Axis::Descendant
                                | Axis::Attribute
                                | Axis::SelfAxis
                                | Axis::DescendantOrSelf
                                | Axis::Namespace
                        ) {
                            return not_a_pattern(
                                s.span,
                                &format!("the {} axis cannot be used in a pattern", axis.name()),
                            );
                        }
                    }
                    StepKind::Expr(inner) => {
                        if i == 0 && rooted(inner) {
                            continue;
                        }
                        parenthesized(inner)?;
                    }
                }
            }
            Ok(())
        }
        _ if rooted(e) => Ok(()),
        _ => parenthesized(e),
    }
}

/// `(pattern)[predicates]`.
fn parenthesized(e: &Expr) -> R {
    match &e.kind {
        ExprKind::Filter { base, .. } => parenthesized(base),
        ExprKind::Binary {
            op: BinaryOp::Union | BinaryOp::Intersect | BinaryOp::Except,
            ..
        }
        | ExprKind::Path { .. } => union(e),
        _ => not_a_pattern(e.span, "only paths, unions and predicates can be used"),
    }
}

/// A variable or an allowed function call, with predicates.
fn rooted(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::VarRef(_) => true,
        ExprKind::Filter { base, .. } => rooted(base),
        ExprKind::FunctionCall { name, args } => {
            let ns = name.uri.as_deref();
            let in_fn = ns.is_none_or(|u| u == FN_NS || u == XSLT_NS) || name.prefix.is_none();
            in_fn
                && matches!(
                    name.local.as_str(),
                    "doc" | "id" | "element-with-id" | "key" | "root"
                )
                && args.iter().all(|a| {
                    matches!(
                        a,
                        Argument::Expr(Expr {
                            kind: ExprKind::Literal(_) | ExprKind::VarRef(_),
                            ..
                        })
                    )
                })
        }
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;
    use crate::tree::Pos;
    use crate::xpath::XPathText;

    fn ok(src: &str) -> bool {
        let mut x = XPathText::default();
        let e = x.expr(src, Pos::default()).unwrap();
        check(&e).is_ok()
    }

    #[test]
    fn patterns() {
        for p in [
            "a",
            "/",
            "a/b//c[1]",
            "@x",
            "a | b",
            "*[@x = 1] except c",
            "id('x')/a",
            "key('k', 'v')//b",
            "$v/a",
            ".[. instance of xs:integer]",
            ".",
            "(a | b)/c",
            "text() | comment()",
            "descendant::x",
            "doc('a.xml')",
            "a/(b | c)[2]",
        ] {
            assert!(ok(p), "{p}");
        }
        for p in [
            "1 + 2",
            "../a",
            "ancestor::a",
            "a = b",
            "count(a)",
            "id(.)/a",
            "a[1] + 1",
        ] {
            assert!(!ok(p), "{p}");
        }
    }
}
