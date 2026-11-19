//! `EXPLAIN` text output.

use std::fmt::Write;

use urdr_xdm::NodeKind;
use urdr_xsd_types::Comparison;

use crate::{NodeTest, Op, OpKind, RangeBound, VarSource};

/// Writes a plan as indented text, one operator per line.
///
/// ```text
/// Path
///   Root
///   AxisStep descendant::lemma
/// ```
#[must_use]
pub fn explain(op: &Op) -> String {
    let mut out = String::new();
    write(op, 0, &mut out);
    out
}

fn kind_name(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Document => "document-node()",
        NodeKind::Element => "element()",
        NodeKind::Attribute => "attribute()",
        NodeKind::Text => "text()",
        NodeKind::Namespace => "namespace-node()",
        NodeKind::ProcessingInstruction => "processing-instruction()",
        NodeKind::Comment => "comment()",
    }
}

fn test_text(test: &NodeTest) -> String {
    match test {
        NodeTest::AnyKind => "node()".into(),
        NodeTest::Kind(k) => kind_name(*k).into(),
        NodeTest::Pi(t) => format!("processing-instruction({t})"),
        NodeTest::Name {
            namespace, local, ..
        } => {
            let local = local.as_deref().unwrap_or("*");
            match namespace.as_deref() {
                None if local == "*" => "*".into(),
                None => format!("*:{local}"),
                Some("") => local.into(),
                Some(ns) => format!("Q{{{ns}}}{local}"),
            }
        }
    }
}

fn comparison(op: Comparison, general: bool) -> &'static str {
    match (op, general) {
        (Comparison::Eq, true) => "=",
        (Comparison::Ne, true) => "!=",
        (Comparison::Lt, true) => "<",
        (Comparison::Le, true) => "<=",
        (Comparison::Gt, true) => ">",
        (Comparison::Ge, true) => ">=",
        (Comparison::Eq, false) => "eq",
        (Comparison::Ne, false) => "ne",
        (Comparison::Lt, false) => "lt",
        (Comparison::Le, false) => "le",
        (Comparison::Gt, false) => "gt",
        (Comparison::Ge, false) => "ge",
    }
}

fn write(op: &Op, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    let mut line = |s: &str| {
        let _ = writeln!(out, "{pad}{s}");
    };
    match &op.kind {
        OpKind::Empty => line("Empty"),
        OpKind::Literal(v) => line(&format!(
            "Literal {} {:?}",
            v.type_annotation(),
            urdr_xsd_types::to_string(v)
        )),
        OpKind::ContextItem => line("ContextItem"),
        OpKind::Root => line("Root"),
        OpKind::Sequence(items) => {
            line("Sequence");
            for i in items {
                write(i, depth + 1, out);
            }
        }
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        } => {
            line(&format!("AxisStep {}::{}", axis.name(), test_text(test)));
            for p in predicates {
                let _ = writeln!(out, "{pad}  Predicate");
                write(p, depth + 2, out);
            }
        }
        OpKind::Path { input, step } => {
            line("Path");
            write(input, depth + 1, out);
            write(step, depth + 1, out);
        }
        OpKind::Filter { input, predicate } => {
            line("Filter");
            write(input, depth + 1, out);
            write(predicate, depth + 1, out);
        }
        OpKind::GeneralComparison { op: c, lhs, rhs } => {
            line(&format!("GeneralComparison {}", comparison(*c, true)));
            write(lhs, depth + 1, out);
            write(rhs, depth + 1, out);
        }
        OpKind::ValueComparison { op: c, lhs, rhs } => {
            line(&format!("ValueComparison {}", comparison(*c, false)));
            write(lhs, depth + 1, out);
            write(rhs, depth + 1, out);
        }
        OpKind::And(a, b) | OpKind::Or(a, b) => {
            line(if matches!(op.kind, OpKind::And(..)) {
                "And"
            } else {
                "Or"
            });
            write(a, depth + 1, out);
            write(b, depth + 1, out);
        }
        OpKind::IndexScan { id, path, .. } => {
            line(&format!("IndexScan #{id} path-index {}", path.text()));
        }
        OpKind::RangeScan {
            id,
            name,
            lower,
            upper,
            fallback,
            ..
        } => {
            line(&format!("RangeScan #{id} range-index {name}"));
            for (label, bound) in [("Lower", lower), ("Upper", upper)] {
                let (how, values) = match bound {
                    RangeBound::Unbounded => continue,
                    RangeBound::Included(v) => ("included", v),
                    RangeBound::Excluded(v) => ("excluded", v),
                };
                let _ = writeln!(out, "{pad}  {label} {how}");
                for v in values {
                    write(v, depth + 2, out);
                }
            }
            write(fallback, depth + 1, out);
        }
        OpKind::Variable { name, source } => match source {
            VarSource::External { default, .. } => {
                line(&format!("Variable {name} external"));
                if let Some(d) = default {
                    let _ = writeln!(out, "{pad}  Default");
                    write(d, depth + 2, out);
                }
            }
            VarSource::Declared { value, .. } => {
                line(&format!("Variable {name}"));
                write(value, depth + 1, out);
            }
        },
    }
}
