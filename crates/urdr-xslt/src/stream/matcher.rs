//! Which nodes the rules of a mode might match, from the last step of
//! each pattern: a quick test the executor makes before it asks the
//! engine. A node no rule might match gets the mode's built-in rule,
//! which the executor applies itself.

use urdr_xq_syntax::ast::{Axis, BinaryOp, Expr, ExprKind, KindTest, NameTest, NodeTest, StepKind};

pub(crate) const ELEMENT: u8 = 1;
pub(crate) const TEXT: u8 = 2;
pub(crate) const COMMENT: u8 = 4;
pub(crate) const PI: u8 = 8;
pub(crate) const DOCUMENT: u8 = 16;
pub(crate) const ATTRIBUTE: u8 = 32;
const ANY: u8 = 63;

/// The nodes one pattern alternative might match: node kinds, and a
/// local name when its last step names one.
#[derive(Debug, Clone)]
struct Test {
    kinds: u8,
    local: Option<String>,
}

/// The tests of the rules of one mode.
#[derive(Debug, Clone, Default)]
pub(crate) struct Matcher {
    tests: Vec<Test>,
}

impl Matcher {
    pub(crate) fn add(&mut self, pattern: &Expr) {
        tests(pattern, &mut self.tests);
    }

    /// Whether a rule might match a node of kind `kind` with local name
    /// `local`.
    pub(crate) fn may_match(&self, kind: u8, local: Option<&str>) -> bool {
        self.tests.iter().any(|t| {
            t.kinds & kind != 0
                && match (&t.local, local) {
                    (Some(l), Some(n)) => l == n,
                    _ => true,
                }
        })
    }
}

fn tests(p: &Expr, out: &mut Vec<Test>) {
    let any = Test {
        kinds: ANY,
        local: None,
    };
    match &p.kind {
        ExprKind::Binary {
            op: BinaryOp::Union,
            lhs,
            rhs,
        } => {
            tests(lhs, out);
            tests(rhs, out);
        }
        ExprKind::Sequence(v) if v.len() == 1 => tests(&v[0], out),
        ExprKind::Filter { base, .. } => tests(base, out),
        ExprKind::Path { steps, root } => match steps.last() {
            None if *root != urdr_xq_syntax::ast::PathRoot::Relative => out.push(Test {
                kinds: DOCUMENT,
                local: None,
            }),
            Some(step) => match &step.kind {
                StepKind::Axis { axis, test, .. } => out.push(step_test(*axis, test)),
                StepKind::Expr(e) => tests(e, out),
            },
            None => out.push(any),
        },
        _ => out.push(any),
    }
}

fn step_test(axis: Axis, test: &NodeTest) -> Test {
    let principal = if axis == Axis::Attribute {
        ATTRIBUTE
    } else {
        ELEMENT
    };
    match test {
        NodeTest::Name(NameTest::Name(n)) => Test {
            kinds: principal,
            local: Some(n.local.clone()),
        },
        NodeTest::Name(NameTest::Local(l)) => Test {
            kinds: principal,
            local: Some(l.clone()),
        },
        NodeTest::Name(_) => Test {
            kinds: principal,
            local: None,
        },
        NodeTest::Kind(k) => Test {
            kinds: match k {
                KindTest::Text => TEXT,
                KindTest::Comment => COMMENT,
                KindTest::Pi(_) => PI,
                KindTest::Document(_) => DOCUMENT,
                KindTest::Element { .. } | KindTest::SchemaElement(_) => ELEMENT,
                KindTest::Attribute { .. } | KindTest::SchemaAttribute(_) => ATTRIBUTE,
                KindTest::AnyKind if axis == Axis::Attribute => ATTRIBUTE,
                _ => ANY,
            },
            local: None,
        },
    }
}
